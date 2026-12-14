//! Pair the same 100 inputs, speaker references and seeds with the saved baseline.
//! Keep raw WAV, alignment, scores and fingerprints outside the studio catalogue.
use super::*;
use serde_json::json;
use std::{io::Write, time::Instant};
use voice_inference::{Model, Request};

pub(crate) fn run(root: &Path, args: &[String]) -> Result<()> {
    ensure!(
        matches!(args.len(), 2 | 3),
        "--compare-native <qwen|qwen17|vox> <cpu|cuda> [1..100]"
    );
    let limit = args
        .get(2)
        .map(|s| s.parse::<usize>())
        .transpose()?
        .unwrap_or(100);
    let bench = root.parent().context("Нет каталога замеров")?;
    compare(root, root, bench, &args[0], &args[1], limit)
}

#[test]
#[ignore = "Requires a separate, provisioned test root and an idle inference device"]
fn native_series() -> Result<()> {
    use std::env;
    let source = PathBuf::from(env::var("VOICE_STUDIO_DATA")?).canonicalize()?;
    let probe = PathBuf::from(env::var("VOICE_NATIVE_PROBE")?).canonicalize()?;
    ensure!(source != probe);
    compare(
        &source,
        &probe,
        &probe,
        &env::var("VOICE_NATIVE_MODEL")?,
        &env::var("VOICE_NATIVE_DEVICE")?,
        env::var("VOICE_NATIVE_LIMIT")
            .unwrap_or_else(|_| "100".into())
            .parse()?,
    )
}

fn compare(
    source: &Path,
    probe: &Path,
    output_root: &Path,
    name: &str,
    device: &str,
    limit: usize,
) -> Result<()> {
    ensure!(
        voice_inference::enabled() && asr::installed(&probe.join("gigaam")),
        "Установи voice-inference и GigaAM v4 ONNX"
    );
    let model: Model = serde_json::from_value(json!(name))?;
    let cuda = match device {
        "cuda" => true,
        "cpu" => false,
        _ => anyhow::bail!("Укажи cpu или cuda"),
    };
    ensure!((1..=100).contains(&limit), "Укажи от 1 до 100 реплик");
    ensure!(
        voice_inference::worker(cuda).is_file(),
        "Нет модуля для {device}"
    );
    let cast = source.join("cast100");
    let refs = load(&cast, "refs.tsv")?;
    let lines = load(&cast, "test.tsv")?;
    ensure!(lines.len() == 100 && refs.len() == 25);
    let mut groups = Groups::new();
    let mut anchors = BTreeMap::new();
    for r in &refs {
        anchors.entry(&r.actor).or_insert(r);
    }
    ensure!(anchors.len() == 5);
    for actor in anchors.keys() {
        let vectors = refs
            .iter()
            .filter(|r| &r.actor == *actor)
            .skip(1)
            .map(|r| similarity::embedding(probe, &r.path).map(|p| p.0))
            .collect::<Result<Vec<_>>>()?;
        ensure!(vectors.len() == 4);
        groups.insert((*actor).clone(), centroid(&vectors)?);
    }
    // Reproduce the original five-speaker order and group seeds directly
    // from cast100. A Python run and its timings.tsv are not prerequisites.
    let mut speakers = BTreeMap::<_, Vec<_>>::new();
    let mut ids = BTreeSet::new();
    for line in &lines {
        ensure!(ids.insert(&line.id) && anchors.contains_key(&line.actor));
        speakers.entry(&line.actor).or_default().push(line);
    }
    ensure!(speakers.len() == 5 && speakers.values().all(|v| v.len() == 20));
    let mut jobs = Vec::with_capacity(100);
    for i in 0..20 {
        let mut hash = blake3::Hasher::new();
        for rows in speakers.values() {
            hash.update(rows[i].id.as_bytes());
        }
        let seed = u32::from_le_bytes(hash.finalize().as_bytes()[..4].try_into()?) & 0x7fff_ffff;
        for (actor, rows) in &speakers {
            jobs.push((rows[i], anchors[actor], seed));
        }
    }
    #[cfg(test)]
    if source.join("qwen/timings.tsv").is_file() {
        let history = fs::read_to_string(source.join("qwen/timings.tsv"))?;
        let runs: Vec<_> = history
            .lines()
            .filter(|s| s.starts_with("fixed\t"))
            .collect();
        ensure!(jobs.len() == runs.len());
        for ((line, reference, seed), row) in jobs.iter().zip(runs) {
            let f: Vec<_> = row.split('\t').collect();
            ensure!(
                f.len() == 8
                    && line.actor == f[1]
                    && line.id == f[2]
                    && reference.id == f[3]
                    && *seed == f[4].parse::<u32>()?
            );
        }
    }
    ensure!(fs2::available_space(output_root)? > 1_500_000_000);
    let dir = tempfile::Builder::new()
        .prefix(&format!("voice-native-{name}-{device}-"))
        .tempdir_in(output_root)?
        .keep();
    eprintln!("Output {}", dir.display());
    let mut times = fs::File::create_new(dir.join("timings.tsv"))?;
    writeln!(times, "actor\tid\tseed\tms\tsamples\trate")?;
    let mut rows = Vec::new();
    let mut faults = vec![];
    let mut total = 0.;
    let start = Instant::now();
    for (i, (line, reference, seed)) in jobs.into_iter().take(limit).enumerate() {
        ensure!(
            !dir.join("STOP").exists() && !probe.join("STOP").exists(),
            "Остановка по запросу"
        );
        let output = dir.join(format!("{}.wav", line.id));
        let tick = Instant::now();
        let reply = voice_inference::execute(
            source,
            Request::Synth {
                model,
                cuda,
                reference: Some(reference.path.clone()),
                text: line.text.clone(),
                style: String::new(),
                seed,
                output: output.clone(),
            },
        );
        let ms = tick.elapsed().as_secs_f64() * 1000.;
        total += ms;
        let result = match reply {
            Ok(data) => data,
            Err(e) => {
                eprintln!("{} {e}", line.id);
                faults.push(json!({"id":line.id,"error":e.to_string()}));
                ensure!(
                    faults.len() < 5 || !rows.is_empty(),
                    "Пять первых дублей отклонены"
                );
                continue;
            }
        };
        writeln!(
            times,
            "{}\t{}\t{}\t{ms:.2}\t{}\t{}",
            line.actor, line.id, seed, result["samples"], result["rate"]
        )?;
        let m = measure(probe, &dir, line, name, &output)?;
        let r = row(line, name, m, &groups)?;
        eprintln!(
            "{}/{} · {} · {:.0} ms · errors={}",
            i + 1,
            limit,
            line.id,
            ms,
            r.errors
        );
        rows.push(r);
        atomic(&dir.join("rows.json"), &serde_json::to_vec_pretty(&rows)?)?;
    }
    let stats = report::summary(&rows.iter().collect::<Vec<_>>())?;
    let summary = json!({"model":name,"cuda":cuda,"requested":limit,"faults":faults,
        "synthesis_s":total/1000.,"elapsed_s":start.elapsed().as_secs_f64(),
        "audio_s":rows.iter().map(|r|r.ms).sum::<usize>() as f64/1000.,"stats":stats});
    atomic(
        &dir.join("summary.json"),
        &serde_json::to_vec_pretty(&summary)?,
    )?;
    eprintln!("{summary}");
    ensure!(rows.len() == limit, "Не все дубли завершены");
    Ok(())
}
