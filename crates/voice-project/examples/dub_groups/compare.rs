use super::*;

// A lexical match is never authorization to replace the recording.
// In particular numbers, negations, alphabet, ё, markup and internal
// punctuation are retained. The stricter grouping also keeps the delivery.
pub(super) fn form(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
pub(super) fn words(s: &str) -> String {
    form(s)
        .trim_end_matches(['.', '!', '?', '…'])
        .trim()
        .to_owned()
}
pub(super) fn ru(s: &str) -> bool {
    s.chars().any(|c| matches!(c, 'А'..='я' | 'ё' | 'Ё'))
}
pub(super) struct Matches {
    pub full: Vec<usize>,
    pub trim: Vec<usize>,
    pub reuse: Vec<usize>,
    pub same_text: HashMap<usize, usize>,
    pub same_voice: HashMap<usize, (usize, f32)>,
    pub wave: HashMap<usize, wave::Check>,
}
pub(super) const MIN_COS: f32 = 0.61;
fn close(a: u32, b: u32) -> bool {
    u64::from(a.max(b)) * 5 <= u64::from(a.min(b)) * 6
}
pub(super) fn prepare(name: &str, dry: bool) -> Result<()> {
    ensure!(key(name));
    let paths = Paths::load()?;
    let bench = paths.bench.canonicalize()?;
    let dir = root_file(&bench, name)?;
    ensure!(dir != bench && dir != root_file(&bench, "voice-studio")?);
    let catalog = Catalog::load(&paths.index)?;
    let hidden = load_project(&bench.join("voice-studio"))?;
    let mut groups = HashMap::<_, Vec<_>>::new();
    for row in &catalog.rows {
        if row.status == "single"
            && row.archive != "audio.rpf"
            && row.samples >= 43_200
            && ru(&row.ru)
            && !row.ru.contains(['~', '{', '['])
            && !row.en.trim().is_empty()
            && !hidden.get(&row.id).is_some_and(|p| p.hidden)
        {
            groups
                .entry((form(&row.ru), form(&row.en)))
                .or_default()
                .push((row.samples, &row.id));
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    for g in groups.values_mut().filter(|g| g.len() > 1) {
        g.sort_unstable();
        for w in g.windows(2) {
            if close(w[0].0, w[1].0) {
                ids.insert(w[0].1);
                ids.insert(w[1].1);
            }
        }
    }
    println!("Оригиналов для проверки тембра {}", ids.len());
    if dry {
        return Ok(());
    }
    let mut text = "id\n".to_string();
    for s in ids {
        text.push_str(s);
        text.push('\n');
    }
    let target = dir.join("voice-needed.tsv");
    if target.try_exists()? {
        ensure!(
            fs::read_to_string(target)? == text,
            "Изменился список. Создайте другую подборку"
        );
    } else {
        let mut f = tempfile::NamedTempFile::new_in(&dir)?;
        f.write_all(text.as_bytes())?;
        f.persist_noclobber(target)?;
    }
    Ok(())
}
pub(super) fn cosine(a: &Print, b: &Print) -> f32 {
    a.vector
        .iter()
        .zip(&b.vector)
        .map(|(x, y)| x * y)
        .sum::<f32>()
        .clamp(-1., 1.)
}
fn compatible(a: &Cue, b: &Cue) -> bool {
    a.role.is_empty() || b.role.is_empty() || a.role == b.role
}
fn listen(a: &Print, b: &Print) -> Option<f32> {
    if a.active.min(b.active) < 900
        || (!a.actor.is_empty() && !b.actor.is_empty() && a.actor != b.actor)
    {
        return None;
    }
    let score = cosine(a, b);
    (score >= MIN_COS).then_some(score)
}

// A clique, not connected components: two voices may both sound close to
// a third one without sounding like one another.
fn suggest(inv: &Inventory, m: &mut Matches, indices: &[usize]) {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &i in indices {
        let row = &inv.audio[i];
        let Some(p) = inv.prints.get(&row.id) else {
            continue;
        };
        if m.reuse[i] != i {
            continue;
        }
        let a = &inv.text[&row.id];
        if let Some(g) = groups.iter_mut().find(|g| {
            g.iter().all(|&j| {
                let other = &inv.audio[j];
                let b = &inv.text[&other.id];
                close(row.samples, other.samples)
                    && compatible(a, b)
                    && listen(p, &inv.prints[&other.id]).is_some()
            })
        }) {
            m.same_voice
                .insert(i, (g[0], cosine(p, &inv.prints[&inv.audio[g[0]].id])));
            g.push(i);
        } else {
            groups.push(vec![i]);
        }
    }
}
fn priority(inv: &Inventory, i: usize) -> (bool, usize, std::cmp::Reverse<u64>, Id) {
    let r = &inv.audio[i];
    (
        !inv.installed.contains(&r.id),
        r.group,
        std::cmp::Reverse(inv.heard.get(&r.id).copied().unwrap_or_default()),
        r.id,
    )
}
fn identical(inv: &Inventory, m: &mut Matches, order: &mut [usize], trim: bool) {
    let key = |i: usize| {
        let r = &inv.audio[i];
        (
            CLOCK[r.group],
            if trim {
                r.trim.as_ref().unwrap_or(&r.full)
            } else {
                &r.full
            },
        )
    };
    order.sort_unstable_by(|&a, &b| {
        key(a)
            .cmp(&key(b))
            .then_with(|| priority(inv, a).cmp(&priority(inv, b)))
    });
    for g in order
        .chunk_by(|&x, &y| key(x) == key(y))
        .filter(|g| g.len() > 1)
    {
        if trim {
            if inv.audio[g[0]].signal {
                for &i in &g[1..] {
                    m.trim[i] = g[0];
                }
            }
            continue;
        }
        let mut valid = true;
        let mut first: Option<&Cue> = None;
        for &i in g {
            m.full[i] = g[0];
            let r = &inv.audio[i];
            if !r.signal || r.samples != inv.audio[g[0]].samples || r.group != inv.audio[g[0]].group
            {
                valid = false;
            }
            if let Some(t) = inv.text.get(&r.id) {
                if let Some(prev) = first {
                    valid &= form(&t.ru) == form(&prev.ru)
                        && form(&t.en) == form(&prev.en)
                        && compatible(t, prev);
                }
                if first.is_none() || !t.role.is_empty() {
                    first = Some(t)
                }
            }
        }
        if valid && let Some(&j) = g.iter().find(|&&i| !inv.hidden.contains(&inv.audio[i].id)) {
            for &i in g {
                if !inv.hidden.contains(&inv.audio[i].id) {
                    m.reuse[i] = j;
                }
            }
        }
    }
}

pub(super) fn match_lines(inv: &Inventory) -> Result<Matches> {
    let mut order = (0..inv.audio.len()).collect::<Vec<_>>();
    let mut m = Matches {
        full: order.clone(),
        trim: order.clone(),
        reuse: order.clone(),
        same_text: HashMap::new(),
        same_voice: HashMap::new(),
        wave: HashMap::new(),
    };
    identical(inv, &mut m, &mut order, false);
    identical(inv, &mut m, &mut order, true);
    let mut text: HashMap<(usize, String), Vec<usize>> = HashMap::new();
    for (i, r) in inv.audio.iter().enumerate() {
        if !r.signal || inv.hidden.contains(&r.id) {
            continue;
        }
        if let Some(t) = inv.text.get(&r.id)
            && ru(&t.ru)
        {
            text.entry((r.group, words(&t.ru))).or_default().push(i);
        }
    }
    for g in text.values_mut().filter(|g| g.len() > 1) {
        g.sort_unstable_by_key(|&i| priority(inv, i));
        for &i in &g[1..] {
            m.same_text.insert(i, g[0]);
        }
        let mut exact: HashMap<(String, String), Vec<usize>> = HashMap::new();
        for &i in g.iter() {
            let cue = &inv.text[&inv.audio[i].id];
            if cue.en.trim().is_empty() || cue.ru.contains(['~', '{', '[']) {
                continue;
            }
            exact
                .entry((form(&cue.ru), form(&cue.en)))
                .or_default()
                .push(i);
        }
        for hits in exact.values().filter(|v| v.len() > 1) {
            suggest(inv, &mut m, hits);
        }
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn recording(id: Id, group: usize, hash: u8) -> Recording {
        Recording {
            id,
            group,
            samples: 96000,
            signal: true,
            full: [hash; 32],
            trim: Some([10; 32]),
        }
    }
    #[test]
    fn identical_excludes_retimed_hidden_and_conflicting() {
        let mut inv = Inventory {
            audio: vec![
                recording(1, 0, 1),
                recording(2, 0, 1),
                recording(3, 0, 1),
                recording(4, 1, 1),
                recording(5, 0, 2),
            ],
            ..Default::default()
        };
        inv.hidden.insert(1);
        inv.installed.insert(3);
        let m = match_lines(&inv).unwrap();
        assert_eq!(m.reuse, [0, 2, 2, 3, 4]);
        assert_eq!(m.trim[4], 2);
        inv.text.insert(
            2,
            Cue {
                ru: "Да.".into(),
                ..Default::default()
            },
        );
        inv.text.insert(
            3,
            Cue {
                ru: "Нет!".into(),
                ..Default::default()
            },
        );
        assert_eq!(match_lines(&inv).unwrap().reuse, [0, 1, 2, 3, 4]);
    }
    #[test]
    fn preferred_copy_is_installed_then_most_frequent() {
        let mut inv = Inventory {
            audio: vec![recording(1, 0, 1), recording(2, 0, 1), recording(3, 0, 1)],
            heard: HashMap::from([(2, 2), (3, 5)]),
            ..Default::default()
        };
        assert_eq!(match_lines(&inv).unwrap().reuse, [2, 2, 2]);
        inv.installed.insert(1);
        assert_eq!(match_lines(&inv).unwrap().reuse, [0, 0, 0]);
    }
    #[test]
    fn literal_guard() {
        assert_eq!(words("  Три  дома!"), words("три дома."));
        for (a, b) in [
            ("Всё", "Все"),
            ("10-33", "1033"),
            ("Здесь", "Не здесь"),
            ("1.2", "12"),
            ("~a~", "~b~"),
        ] {
            assert_ne!(words(a), words(b));
        }
    }
    #[test]
    fn direct_checks_do_not_chain_voices() {
        let mut inv = Inventory::default();
        for (i, angle) in [0_f32, 0.5, -0.5, 0., 0., 0., 0.].into_iter().enumerate() {
            let id = i as Id + 1;
            inv.audio.push(recording(id, 0, i as u8));
            inv.text.insert(
                id,
                Cue {
                    ru: if id == 4 { "Я тут?" } else { "Я тут!" }.into(),
                    en: "I am here!".into(),
                    ..Default::default()
                },
            );
            inv.prints.insert(
                id,
                Print {
                    active: if id == 5 { 400 } else { 1900 },
                    vector: vec![angle.cos(), angle.sin()],
                    actor: if id == 6 { "B" } else { "A" }.into(),
                    ..Default::default()
                },
            );
        }
        inv.audio[6].samples *= 2;
        let m = match_lines(&inv).unwrap();
        assert_eq!(m.same_voice.len(), 1);
        assert_eq!(m.same_voice[&1].0, 0);
        assert!(m.same_text.contains_key(&3));
        assert_eq!(m.reuse, (0..7).collect::<Vec<_>>());
    }
}
