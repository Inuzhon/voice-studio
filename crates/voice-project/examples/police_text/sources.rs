//! Text in localized.tsv is backed by a selected audio ID, a job-scoped
//! stream key and a Russian draft. It is not a scanner sentence-hash lookup.
use super::*;
const CATALOG: &str = "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k";
pub(super) const AUDIO: &str =
    "id\tarchive\tselector\tstream\tsamples48k\toffset\tsize\tstreams\tname32";

#[derive(Default)]
pub(super) struct Cue {
    pub job: String,
    pub en: String,
    pub ru: String,
    pub source: String,
    pub category: String,
}
pub(super) fn lines(root: &Path) -> Result<HashMap<String, Cue>> {
    let mut cues = HashMap::<String, Cue>::new();
    let mut translations = HashMap::new();
    for job in ["center", "heli", "unitf", "unitm", "copf", "copm"] {
        let dir = root.join("jobs").join(job);
        let selection: Value = serde_json::from_slice(&fs::read(dir.join("selection.json"))?)?;
        let source = selection["source"]
            .as_str()
            .context("No selection source")?;
        let mut picks = HashMap::new();
        for row in tsv(&dir.join("subset.tsv"), AUDIO)?.lines() {
            let row = row?;
            let [id, archive, sel, stream, n, _, _, _, _] = fields(&row)?;
            let bank = sel.split_once('/').context("Bad selector")?.0;
            ensure!(archive == "audio.rpf" && (sel == source || bank == source));
            ensure!(
                picks
                    .insert(
                        stream.to_owned(),
                        (id.to_owned(), sel.to_owned(), n.parse::<u32>()?)
                    )
                    .is_none()
            );
        }
        let mut seen = HashSet::new();
        for row in tsv(&dir.join("text-0.tsv"), "id\tstream\tms\ttext")?.lines() {
            let row = row?;
            let [id, stream, ms, en] = fields(&row)?;
            let (original, selector, n) = picks.get(stream).context("ASR for missing stream")?;
            let clock = if matches!(source, CENTRAL | HELI) {
                32
            } else {
                48
            };
            ensure!(
                id == original
                    && (*n / clock).abs_diff(ms.parse()?) <= 1
                    && seen.insert(stream.to_owned()),
                "Job {job} mismatched {id}"
            );
            let entry = Cue {
                job: job.into(),
                en: en.trim().into(),
                source: "job-asr".into(),
                ..Cue::default()
            };
            ensure!(cues.insert(id.into(), entry).is_none());
            ensure!(selector.starts_with(source));
        }
        let ru = fs::read_to_string(dir.join("ru.tsv"))?;
        for s in ru
            .trim_start_matches('\u{feff}')
            .lines()
            .filter(|s| !s.trim().is_empty())
        {
            let [stream, text, _] = fields(s)?;
            let (id, sel, n) = picks
                .get(stream)
                .context("Translation for missing stream")?;
            ensure!(
                !text.trim().is_empty() && seen.contains(stream),
                "No ASR for {job} {stream}"
            );
            ensure!(
                translations
                    .insert(
                        id.clone(),
                        (sel.clone(), stream.to_owned(), *n, text.to_owned())
                    )
                    .is_none()
            );
        }
    }
    for line in tsv(&root.join("localized.tsv"), CATALOG)?.lines() {
        let line = line?;
        let [
            status,
            wave,
            stream,
            label,
            job,
            ru,
            en,
            archive,
            bank,
            _,
            selector,
            _,
            codec,
            n,
        ] = fields(&line)?;
        ensure!(status == "single" && archive == "audio.rpf" && codec == "Opus-mono");
        let id = super::recordings::identity(wave, stream, label, selector, n);
        let (source, key, length, text) = translations
            .remove(&id)
            .with_context(|| format!("Unverified translation {id}"))?;
        let cue = cues.get_mut(&id).context("No matching job")?;
        ensure!(
            cue.job == job
                && source == selector
                && key == stream
                && n.parse::<u32>()? == length
                && text == ru,
            "Translation address mismatch {id}"
        );
        ensure!(
            cue.en.split_whitespace().eq(en.split_whitespace()),
            "ASR mismatch {id}"
        );
        cue.ru = text;
        cue.category = bank.split('/').nth(3).unwrap_or_default().into();
    }
    ensure!(translations.is_empty(), "Unlinked Russian translations");
    let file = root.join("transcripts.jsonl");
    if file.try_exists()? {
        for row in BufReader::new(File::open(file)?).lines() {
            let row = row?;
            if row.trim().is_empty() {
                continue;
            }
            let [id, en]: [String; 2] = serde_json::from_str(&row)?;
            if !en.trim().is_empty() && !en.contains(['\r', '\n', '\t']) {
                cues.entry(id).or_insert(Cue {
                    en,
                    source: "journal-asr".into(),
                    ..Cue::default()
                });
            }
        }
    }
    Ok(cues)
}

pub(super) struct Ped {
    pub actor: String,
    pub group: String,
    pub selector: String,
    pub stream: u32,
    pub ms: u32,
    pub context: String,
    pub ordinal: u32,
}
#[derive(Default)]
pub(super) struct Cast {
    pub rows: HashMap<String, Ped>,
    pub groups: HashMap<String, (String, String)>,
    pub summary: Value,
}
pub(super) fn variant_hash(context: u32, ordinal: u32) -> u32 {
    joaat(context, &format!("_{ordinal:02}")) & 0x1fff_ffff
}
pub(super) fn cast(root: &Path) -> Result<Cast> {
    let dir = root.join("banknames");
    let mut data = Cast::default();
    let mut expected = BTreeMap::<String, u32>::new();
    let mut roles = BTreeMap::<String, usize>::new();
    let mut actor_set = HashSet::new();
    for row in tsv(&dir.join("police-peds.tsv"),"selector\tvoice\tgroup\tname32\tactor_joaat\trel_first_bank\trel_rows\trel_verbatim_field_sum\tstreams")?.lines(){
        let row=row?;
        let [sel,actor,group,name,actor_hash,_,_,sum,total]=fields(&row)?;
        ensure!(sel.starts_with(PED)&&joaat(0,actor)==hex(actor_hash)?&&joaat(0,&format!("{actor}.awc"))==hex(name)? && sum==total,
            "Voice hash or metadata count mismatch for {actor}");
        ensure!(actor_set.insert(actor.to_owned()));
        *roles.entry(group.into()).or_default()+=1;
        ensure!(data.groups.insert(sel.into(),(actor.into(),group.into())).is_none());
        expected.insert(sel.into(),total.parse()?);
    }
    // A context is not a text. Validate every actor's position in the
    // context/variant map against the independent stream number in the AWC.
    let mut contexts = HashMap::new();
    let mut streams = HashMap::new();
    let mut pairs = HashMap::new();
    for row in tsv(
        &dir.join("police-contexts.tsv"),
        "context\tvariant\tpolice_lines\tvoices_total\tvoice\tgroup\tid\tselector\tstream\tms",
    )?
    .lines()
    {
        let row = row?;
        let [ctx, v, police, all, actor, group, id, sel, stream, ms] = fields(&row)?;
        let ordinal = v.parse::<u32>()?;
        let context = hex(ctx)?;
        let stream = hex(stream)?;
        let key = (context, ordinal);
        let (a, g) = data.groups.get(sel).context("Unknown Ped actor")?;
        ensure!(
            a == actor && g == group && ordinal > 0 && variant_hash(context, ordinal) == stream,
            "Unverified stream {ctx}/{v}/{actor}"
        );
        let total = police.parse::<u32>()?;
        let (size, seen) = contexts.entry(context).or_insert((total, 0u32));
        ensure!(total == *size);
        *seen += 1;
        ensure!(
            streams.insert(stream, key).is_none_or(|old| old == key),
            "Ambiguous Ped stream {stream:X}"
        );
        let expected_count = all.parse::<u32>()?;
        let (target, n) = pairs.entry(key).or_insert((expected_count, 0u32));
        ensure!(*target == expected_count);
        *n += 1;
        let remaining = expected.get_mut(sel).unwrap();
        *remaining = remaining.checked_sub(1).context("Too many Ped streams")?;
        ensure!(
            data.rows
                .insert(
                    id.into(),
                    Ped {
                        actor: actor.into(),
                        group: group.into(),
                        selector: sel.into(),
                        stream,
                        ms: ms.parse()?,
                        context: ctx.into(),
                        ordinal
                    }
                )
                .is_none()
        );
    }
    ensure!(
        expected.values().all(|n| *n == 0)
            && pairs.values().all(|(a, b)| a >= b)
            && contexts.values().all(|(a, b)| a == b)
    );
    data.summary = json!({"speakers_by_group":roles,"ped_voices":data.groups.len(),
        "contexts":contexts.len(),"context_variants":pairs.len(),"streams":data.rows.len(),
        "variants_with_multiple_voices":pairs.values().filter(|(_,count)|*count>1).count()});
    Ok(data)
}
