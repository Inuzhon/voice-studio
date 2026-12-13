use super::budget::Budget;
use super::compare::Matches;
use super::*;

#[derive(Default, Serialize)]
struct Stats {
    streams: usize,
    full_unique: usize,
    full_signal: usize,
    core_unique: usize,
    no_signal: usize,
    hidden: usize,
    active: usize,
    heard: usize,
    covered_voice: usize,
    identified: usize,
    localized: usize,
    unique_text: usize,
    review_voice: usize,
    review_cost: f64,
    wave_checked: usize,
    wave_identical: usize,
    wave_close: usize,
    wave_cost: f64,
    need: usize,
    reusable: usize,
    known: usize,
    known_chars: usize,
    inferred_chars: f64,
    cost_known: u64,
    cost_inferred: u64,
    savings: f64,
    queue: usize,
    queue_known: usize,
    queue_cost: f64,
    queue_known_cost: f64,
    #[serde(skip)]
    full: HashSet<usize>,
    #[serde(skip)]
    signal: HashSet<usize>,
    #[serde(skip)]
    core: HashSet<usize>,
    #[serde(skip)]
    text: HashSet<String>,
}
impl Stats {
    fn observe(&mut self, inv: &Inventory, m: &Matches, b: &Budget, i: usize, chars: usize) {
        let r = &inv.audio[i];
        self.streams += 1;
        self.full.insert(m.full[i]);
        if r.signal {
            self.signal.insert(m.full[i]);
            self.core.insert(m.trim[i]);
        } else {
            self.no_signal += 1;
        }
        if inv.hidden.contains(&r.id) {
            self.hidden += 1;
            return;
        }
        if inv.heard.contains_key(&r.id) {
            self.heard += 1;
        }
        let active = inv.installed.contains(&r.id);
        self.active += usize::from(active);
        if !r.signal {
            return;
        }
        if let Some(p) = inv.prints.get(&r.id) {
            self.covered_voice += 1;
            if !p.actor.is_empty() {
                self.identified += 1;
            }
        }
        if chars > 0 {
            self.localized += 1;
            self.text.insert(compare::words(&inv.text[&r.id].ru));
        }
        if active {
            return;
        }
        // The global mono index includes animal sounds, objects and music.
        // Keep them in the inventory, never bill them as speech.
        if r.group == OTHER {
            return;
        }
        let n = if chars > 0 {
            chars as f64
        } else {
            b.predicted(r)
        };
        let credits = (n + b.tag) * b.rate;
        if m.reuse[i] != i {
            self.reusable += 1;
            self.savings += credits;
            return;
        }
        self.need += 1;
        if m.same_voice.contains_key(&i) {
            self.review_voice += 1;
            self.review_cost += credits;
            if let Some(q) = m.wave.get(&i) {
                self.wave_checked += 1;
                self.wave_identical += usize::from(q.kind == "identical");
                self.wave_close += usize::from(q.kind == "close");
                if matches!(q.kind, "identical" | "close") {
                    self.wave_cost += credits;
                }
            }
        }
        if chars > 0 {
            self.known += 1;
            self.known_chars += chars;
        } else {
            self.inferred_chars += n;
        }
        if inv.heard.contains_key(&r.id) {
            self.queue += 1;
            self.queue_cost += credits;
            if chars > 0 {
                self.queue_known += 1;
                self.queue_known_cost += credits;
            }
        }
    }
    fn finish(&mut self, b: &Budget) {
        self.full_unique = self.full.len();
        self.full_signal = self.signal.len();
        self.core_unique = self.core.len();
        self.unique_text = self.text.len();
        self.cost_known =
            ((self.known_chars as f64 + self.known as f64 * b.tag) * b.rate).round() as u64;
        self.cost_inferred = ((self.inferred_chars + (self.need - self.known) as f64 * b.tag)
            * b.rate)
            .round() as u64;
        self.inferred_chars = self.inferred_chars.round();
        self.savings = self.savings.round();
        self.review_cost = self.review_cost.round();
        self.wave_cost = self.wave_cost.round();
        self.queue_cost = self.queue_cost.round();
        self.queue_known_cost = self.queue_known_cost.round();
    }
}

pub(super) fn summarize(
    inv: &Inventory,
    b: &Budget,
    m: &Matches,
    trial: Option<&str>,
) -> Result<Value> {
    let mut groups: [Stats; NAMES.len()] = Default::default();
    let mut speech = Stats::default();
    let mut police = Stats::default();
    let mut chapters: BTreeMap<u8, Stats> = BTreeMap::new();
    let mut total = Stats::default();
    for (i, r) in inv.audio.iter().enumerate() {
        let text = inv.text.get(&r.id);
        let chars = text.map_or(0, |t| budget::length(&t.ru));
        groups[r.group].observe(inv, m, b, i, chars);
        total.observe(inv, m, b, i, chars);
        if r.group != OTHER {
            speech.observe(inv, m, b, i, chars);
        }
        if (1..=3).contains(&r.group) {
            police.observe(inv, m, b, i, chars);
        }
        if let Some(t) = text
            && t.chapter > 0
        {
            chapters
                .entry(t.chapter)
                .or_default()
                .observe(inv, m, b, i, chars);
        }
    }
    let mut map = BTreeMap::new();
    for (name, g) in NAMES.into_iter().zip(&mut groups) {
        g.finish(b);
        map.insert(name, g);
    }
    for g in chapters.values_mut() {
        g.finish(b);
    }
    total.finish(b);
    speech.finish(b);
    police.finish(b);
    ensure!(total.streams == map.values().map(|g| g.streams).sum::<usize>());
    Ok(
        json!({"version":1,"trial":trial,"hashes":inv.hashes,"aliases":inv.aliases.len(),
        "threshold":compare::MIN_COS,"pricing":b,"groups":map,"combined":total,"chapters":chapters,
        "speech":speech,"police":police,
        "distinct_heard_in_log":inv.heard.len(),"available_prints":inv.prints.len()}),
    )
}
pub(super) fn evidence(data: &mut Value, source: &Path, b: &Budget) -> Result<()> {
    for (name, file) in [
        ("packets", "audio-fragments.json"),
        ("prints", "speakers-report.json"),
        ("grammar", "police.json"),
    ] {
        let p = source.join(file);
        if !p.try_exists()? {
            continue;
        }
        let raw = fs::read(root_file(source, file)?)?;
        ensure!(raw.len() < 2_000_000);
        data["hashes"][file] = json!(blake3::hash(&raw).to_hex().as_str());
        data[name] = serde_json::from_slice(&raw)?;
    }
    if data["packets"].is_object() {
        ensure!(
            data["packets"]["playbackHz"] == 32000
                && data["packets"]["thresholdMs"] == json!([300, 600])
        );
        for (i, key) in ["center", "heli"].into_iter().enumerate() {
            ensure!(data["packets"]["inputs"][i]["scanned"] == data["groups"][key]["streams"]);
        }
    }
    if data["prints"].is_object() {
        ensure!(
            data["prints"]["originals"] == data["available_prints"]
                && data["prints"]["dimensions"] == 256,
            "Не совпадают версии слепков"
        );
    }
    if data["grammar"].is_object() {
        data["radio_plans"] = radio(&data["grammar"], b)?;
    }
    Ok(())
}
fn radio(p: &Value, b: &Budget) -> Result<Value> {
    let mut result = json!({});
    let english = &p["english_grammar"];
    for scenario in ["sentences", "active_parts", "nested_parts"] {
        let (mut n, mut chars, mut volume) = (0u64, 0u64, 0.);
        for (g, i) in [("central", 1), ("heli", 2)] {
            let m = if scenario == "sentences" {
                &english["sentences"][g]["sentences"]["unique"]
            } else {
                &english[g][scenario]["unique_combined"]
            };
            let lines = m["count"].as_u64().context("Количество подстановок")?;
            let units = m["characters"].as_u64().context("Объём подстановок")?;
            let base = &p["pricing"][g]["asr_all"];
            let ratio = base["ru_per_en"]
                .as_f64()
                .context("Нет пар для калибровки")?;
            ensure!(
                (0.1..=4.).contains(&ratio) && base["rows"] == b.samples[i].localized,
                "Обновите таблицу стоимости рации"
            );
            volume += units as f64 * ratio;
            n += lines;
            chars += units;
        }
        result[scenario] = json!({"count":n,"en":chars,"ru":volume.round(),"cost":((volume+n as f64*b.tag)*b.rate).round()});
    }
    Ok(result)
}
fn safe(s: &str) -> String {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.starts_with(['=', '+', '-', '@']) {
        format!("'{t}")
    } else {
        t
    }
}
fn tab(out: &Path, name: &str, head: &str) -> Result<BufWriter<File>> {
    let mut writer = BufWriter::new(File::create_new(out.join(name))?);
    writeln!(writer, "{head}")?;
    Ok(writer)
}
pub(super) fn publish(path: &Path, inv: &Inventory, m: &Matches, data: &Value) -> Result<()> {
    let mut pairs = Vec::new();
    let mut links = tab(
        path,
        "matches.tsv",
        "id\tother\tgroup\tbasis\tvoice_cosine\tinstalled_other\tlabel\tru\ten\tprofile\tprofile_cosine\tinstalled\twave\twave_cosine\toffset_samples",
    )?;
    let mut alias = tab(path, "overlaps.tsv", "id\tother\tlabel\tpublished_old")?;
    for (old, new) in BTreeMap::from_iter(inv.aliases.iter()) {
        writeln!(
            alias,
            "{old:024x}\t{new:024x}\t{}\t{}",
            safe(&inv.text[old].label),
            inv.installed.contains(old)
        )?;
    }
    let mut work = tab(
        path,
        "queue.tsv",
        "id\tgroup\taction\tsame_audio\tprofile\tlabel\tru\tplays",
    )?;
    let mut queue = Vec::new();
    for (i, r) in inv.audio.iter().enumerate() {
        if inv.hidden.contains(&r.id) || r.group == OTHER {
            continue;
        }
        let group = NAMES[r.group];
        let t = inv.text.get(&r.id);
        let p = inv.prints.get(&r.id);
        let label = || t.map(|x| safe(&x.label)).unwrap_or_default();
        let ru = || t.map(|x| safe(&x.ru)).unwrap_or_default();
        let profile = || p.map(|x| safe(&x.actor)).unwrap_or_default();
        if let Some(&hits) = inv.heard.get(&r.id)
            && !inv.installed.contains(&r.id)
        {
            let reason = if !r.signal {
                "signal_review"
            } else if m.reuse[i] != i {
                "same_audio"
            } else if m.same_voice.contains_key(&i) {
                "voice_review"
            } else if compare::ru(&ru()) {
                "translated"
            } else {
                "recognize"
            };
            queue.push((
                std::cmp::Reverse(hits),
                format!(
                    "{:024x}\t{group}\t{reason}\t{:024x}\t{}\t{}\t{}\t{hits}",
                    r.id,
                    inv.audio[m.reuse[i]].id,
                    profile(),
                    label(),
                    ru()
                ),
            ));
        }
        let mut write = |other: usize, reason: &str, score: String| -> Result<()> {
            let target = inv.audio[other].id;
            if inv.hidden.contains(&target) {
                return Ok(());
            }
            let wave = m.wave.get(&i).filter(|_| reason == "text_voice_review");
            if reason != "text_only" {
                let clip = |k: Id| {
                    let name = format!("{k:024x}");
                    let wav = path.join("../voice-wav").join(format!("{name}.wav"));
                    json!({"id":name,"label":inv.text.get(&k).map(|s|&s.label),"ru":inv.text.get(&k).map(|s|&s.ru),
                        "installed":inv.installed.contains(&k),"wav":wav.is_file()})
                };
                pairs.push(json!({"a":clip(r.id),"b":clip(target),"group":group,"reason":reason,"score":score,"wave":wave}));
            }
            writeln!(
                links,
                "{:024x}\t{target:024x}\t{group}\t{reason}\t{score}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                r.id,
                inv.installed.contains(&target),
                label(),
                ru(),
                t.map(|x| safe(&x.en)).unwrap_or_default(),
                profile(),
                p.map(|x| format!("{:.4}", x.confidence))
                    .unwrap_or_default(),
                inv.installed.contains(&r.id),
                wave.map_or("", |x| x.kind),
                wave.map(|x| format!("{:.6}", x.score)).unwrap_or_default(),
                wave.map(|x| x.offset.to_string()).unwrap_or_default()
            )?;
            Ok(())
        };
        if !r.signal {
            continue;
        }
        if m.reuse[i] != i {
            write(m.reuse[i], "exact", String::new())?;
        } else if m.full[i] != i {
            write(m.full[i], "metadata_review", String::new())?;
        }
        if m.trim[i] != i && m.full[m.trim[i]] != m.full[i] {
            write(m.trim[i], "timing_review", String::new())?;
        }
        if let Some(&(j, s)) = m.same_voice.get(&i) {
            write(j, "text_voice_review", format!("{s:.4}"))?;
        } else if let Some(&j) = m.same_text.get(&i) {
            write(j, "text_only", String::new())?;
        }
    }
    queue.sort_unstable();
    for (_, row) in queue {
        writeln!(work, "{row}")?;
    }
    links.flush()?;
    alias.flush()?;
    work.flush()?;
    fs::write(path.join("stats.json"), serde_json::to_vec_pretty(data)?)?;
    let summary =
        serde_json::to_string(&json!({"data":data,"matches":pairs}))?.replace('<', "\\u003c");
    fs::write(
        path.join("index.html"),
        include_str!("report.html").replace("/*DATA*/", &summary),
    )?;
    Ok(())
}
