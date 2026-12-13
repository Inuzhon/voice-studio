//! Verify physical addresses and embedded stream numbers before exposing text.
//! The dispatch banks contain numbered containers, not one actor per container.
use super::*;
use serde::{Deserialize, Serialize};

pub(super) fn identity(wave: &str, stream: &str, label: &str, selector: &str, n: &str) -> String {
    let key = format!("{wave}\n{stream}\n{label}\naudio.rpf\n{selector}\n{n}\nsingle");
    blake3::hash(key.as_bytes()).to_hex()[..24].to_owned()
}

#[derive(Deserialize)]
struct Container {
    hash: String,
    name: Option<String>,
    name32: String,
    real: u64,
    start: u64,
}
fn containers(root: &Path) -> Result<HashMap<String, Container>> {
    let mut list = HashMap::new();
    for bank in [CENTRAL, HELI, PED] {
        let file = root.join(format!("banknames/{bank}.json"));
        let items: Vec<Container> = serde_json::from_slice(&fs::read(file)?)?;
        let mut buckets = HashSet::new();
        for entry in items {
            if bank != PED {
                let name = entry.name.as_deref().context("Unknown scanner AWC")?;
                let bucket =
                    u16::from_str_radix(name.strip_suffix(".awc").context("Not an AWC")?, 16)?;
                ensure!(
                    bucket < 512 && buckets.insert(bucket) && hex(&entry.name32)? == joaat(0, name),
                    "Scanner filename mismatch: {name}"
                );
            }
            ensure!(
                list.insert(format!("{bank}/{}", entry.hash), entry)
                    .is_none()
            );
        }
        ensure!(bank == PED || buckets.len() == 512);
    }
    Ok(list)
}

#[derive(Default, Serialize)]
struct Count {
    recordings: usize,
    localized: usize,
    en_asr: usize,
    missing: usize,
    samples: u64,
    #[serde(skip)]
    actors: HashSet<String>,
}
#[derive(Default)]
struct Streams {
    files: HashSet<u16>,
    numbers: HashSet<u32>,
    addresses: HashSet<(u32, u16)>,
}
impl Streams {
    fn add(&mut self, stream: u32, bucket: u16) -> Result<()> {
        self.files.insert(bucket);
        self.numbers.insert(stream);
        ensure!(
            self.addresses.insert((stream, bucket)),
            "Duplicate stream {stream:X} in {bucket:x}.awc"
        );
        Ok(())
    }
    fn summary(&self) -> Value {
        let repeats = self.addresses.len() - self.numbers.len();
        json!({"files":self.files.len(),"unique_stream_numbers":self.numbers.len(),
           "stream_number_repetitions":repeats,"different_files_same_stream":repeats})
    }
}
#[derive(Default)]
struct Fingerprints {
    hashes: HashMap<blake3::Hash, u8>,
    counts: [usize; 3],
    silence: [usize; 3],
}
impl Fingerprints {
    fn add(&mut self, index: usize, digest: &str, signal: bool) -> Result<()> {
        if signal {
            *self
                .hashes
                .entry(blake3::Hash::from_hex(digest)?)
                .or_default() |= 1 << index;
            self.counts[index] += 1;
        } else {
            self.silence[index] += 1;
        }
        Ok(())
    }
    fn summary(&self) -> Value {
        let mut result = json!({"distinct_across_banks":self.hashes.len()});
        for (i, key) in ["central", "heli", "ped"].into_iter().enumerate() {
            let unique = self.hashes.values().filter(|&&b| b & (1 << i) != 0).count();
            result[key] = json!({"signal":self.counts[i],"no_signal":self.silence[i],"unique":unique,
                "redundant":self.counts[i]-unique});
        }
        result["shared_central_and_heli"] =
            json!(self.hashes.values().filter(|&&b| b & 3 == 3).count());
        result
    }
}

pub(super) fn measure(
    root: &Path,
    stage: &Path,
    audio: Option<&Path>,
    mut cues: HashMap<String, sources::Cue>,
) -> Result<Value> {
    let mut cast = sources::cast(root)?;
    let files = containers(root)?;
    let mut scanner = [Streams::default(), Streams::default()];
    let mut roles = BTreeMap::<String, Count>::new();
    let mut addresses = HashSet::new();
    let mut bases = HashMap::new();
    let mut containers = HashMap::new();
    let mut translated = HashSet::new();
    let mut per_actor = HashSet::new();
    let mut by_context = HashMap::<u32, HashSet<String>>::new();
    let mut audio_rows = audio
        .map(|path| {
            tsv(
                path,
                "id\thash\ttrim\tsamples\tskip\tpackets\thead\ttail\tsignal",
            )
        })
        .transpose()?;
    let (mut hashes, mut trimmed) = (Fingerprints::default(), Fingerprints::default());
    let mut audio_line = String::new();
    let mut raw = tsv(&root.join("index/ambient-map.tsv"), sources::AUDIO)?;
    let mut output = BufWriter::with_capacity(256 * 1024, File::create(stage.join("police.tsv"))?);
    writeln!(
        output,
        "id\tgroup\tactor\ten\tru\tconfidence\tbank\tcontainer\tstream\tcontext\tvariant\tsamples\thz\ten_source\tru_source\tjob\tcategory\tactor_source"
    )?;
    let mut row = String::new();
    let mut processed = 0;
    loop {
        row.clear();
        if raw.read_line(&mut row)? == 0 {
            break;
        }
        let [id, archive, sel, stream, n, at, len, count, name32] = fields(&row)?;
        let (bank, file) = sel.split_once('/').context("Bad selector")?;
        processed += 1;
        let fingerprints = if let Some(source) = &mut audio_rows {
            audio_line.clear();
            ensure!(
                source.read_line(&mut audio_line)? > 0,
                "Missing digest row {processed}"
            );
            let [check, hash, trim, samples, _, _, _, _, signal] = fields(&audio_line)?;
            ensure!(
                check == id && samples == n && matches!(signal, "1" | "0"),
                "Digest row mismatch {processed} ({check} != {id})"
            );
            Some((hash, trim, signal == "1"))
        } else {
            None
        };
        let bank_i = match bank {
            CENTRAL => 0,
            HELI => 1,
            PED if cast.groups.contains_key(sel) => 2,
            _ => continue,
        };
        let samples = n.parse::<u32>()?;
        let file_entry = files.get(sel).context("Container missing from index")?;
        let base = at
            .parse::<u64>()?
            .checked_sub(file_entry.start)
            .context("Invalid archive offset")?;
        ensure!(
            bases
                .insert(bank.to_owned(), base)
                .is_none_or(|old| old == base),
            "Inconsistent bank offset {sel}"
        );
        ensure!(
            archive == "audio.rpf"
                && samples > 0
                && file_entry.name32 == name32
                && file_entry.real == len.parse::<u64>()?,
            "Metadata mismatch {sel}"
        );
        let (expected, actual) = containers
            .entry(sel.to_owned())
            .or_insert((count.parse::<u32>()?, 0u32));
        ensure!(*expected == count.parse::<u32>()?);
        *actual += 1;
        let number = hex(stream)?;
        ensure!(stream.len() == 8 && number < 1 << 29);
        let wave = format!("AMBIENT_{}AU_{}_{stream}", &bank[2..], &file[2..]);
        let label = format!("AMBIENT_{}_{}_{stream}", &bank[2..], &file[2..]);
        ensure!(
            identity(&wave, stream, &label, sel, n) == id
                && addresses.insert(u128::from_str_radix(id, 16)?),
            "Unverified or duplicate audio ID {id}"
        );
        let ped = cast.rows.remove(id);
        let (group, actor, context, variant, hz, actor_source) = if bank_i < 2 {
            ensure!(ped.is_none());
            let name = file_entry.name.as_deref().unwrap();
            let bucket = u16::from_str_radix(name.strip_suffix(".awc").unwrap(), 16)?;
            scanner[bank_i].add(number, bucket)?;
            let (g, a) = if bank_i == 0 {
                ("central", "dispatch_central")
            } else {
                ("heli", "dispatch_heli")
            };
            (g, a, "", String::new(), 32_000, "bank")
        } else {
            let p = ped
                .as_ref()
                .with_context(|| format!("Ped missing from contexts: {id}"))?;
            ensure!(
                p.selector == sel && p.stream == number && p.ms.abs_diff(samples / 48) <= 1,
                "Ped mismatch {id}"
            );
            ensure!(joaat(0, &format!("{}.awc", p.actor)) == hex(name32)?);
            (
                p.group.as_str(),
                p.actor.as_str(),
                p.context.as_str(),
                p.ordinal.to_string(),
                48_000,
                "ped_awc",
            )
        };
        let stats = roles.entry(group.into()).or_default();
        stats.recordings += 1;
        stats.samples += u64::from(samples);
        if !stats.actors.contains(actor) {
            stats.actors.insert(actor.into());
        }
        let cue = cues.remove(id).unwrap_or_default();
        let en = cue.en.as_str();
        let ru = cue.ru.as_str();
        let confidence = if !ru.is_empty() {
            stats.localized += 1;
            translated.insert(ru.to_owned());
            per_actor.insert((actor.to_owned(), ru.to_owned()));
            if bank_i == 2 {
                by_context.entry(number).or_default().insert(ru.to_owned());
            }
            "exact"
        } else if !en.is_empty() {
            "asr_only"
        } else {
            stats.missing += 1;
            "unresolved"
        };
        if !en.is_empty() {
            stats.en_asr += 1;
        }
        if let Some((hash, trim, signal)) = fingerprints {
            hashes.add(bank_i, hash, signal)?;
            trimmed.add(bank_i, trim, signal)?;
        }
        let ru_source = if ru.is_empty() { "" } else { "localized+job" };
        writeln!(
            output,
            "{id}\t{group}\t{actor}\t{en}\t{ru}\t{confidence}\t{bank}\t{file}\t{stream}\t{context}\t{variant}\t{samples}\t{hz}\t{}\t{ru_source}\t{}\t{}\t{actor_source}",
            cue.source, cue.job, cue.category
        )?;
    }
    output.flush()?;
    ensure!(
        cast.rows.is_empty() && cues.values().all(|c| c.job.is_empty()),
        "Dangling source records"
    );
    if let Some(a) = &mut audio_rows {
        ensure!(a.read_line(&mut audio_line)? == 0, "Extra audio hashes");
    }
    let mismatches = containers
        .iter()
        .filter(|(_, (a, b))| a != b)
        .map(|(sel, (a, b))| (sel, json!({"header":a,"observed":b})))
        .collect::<BTreeMap<_, _>>();
    let mut summary = json!({
        "rows":addresses.len(),"ambient_rows_read":processed,"groups":roles,
        "actors_by_group":roles.iter().map(|(k,r)|(k,r.actors.len())).collect::<BTreeMap<_,_>>(),
        "ped":cast.summary,"central":scanner[0].summary(),"heli":scanner[1].summary(),
        "shared_stream_numbers":scanner[1].numbers.intersection(&scanner[0].numbers).count(),
        "shared_stream_and_file":scanner[1].addresses.intersection(&scanner[0].addresses).count(),
        "incomplete_containers":mismatches.len(),"container_mismatches":mismatches,
        "localized_unique_ru":translated.len(),"localized_unique_actor_ru":per_actor.len(),
        "ped_localized_context_variants":by_context.len(),"ped_same_context_with_different_ru":by_context.values().filter(|v|v.len()>1).count()
    });
    if audio.is_some() {
        summary["audio"] = json!({"raw":hashes.summary(),"trim":trimmed.summary()});
    }
    Ok(summary)
}
