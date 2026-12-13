//! Compare only the indexed mono streams. Keep the unmodified game's packet hashes.
use super::*;
/// A re-encoded copy of the same Opus stream stays strongly correlated with
/// the original. A different sentence, even in a similar voice, does not.
pub(super) fn same_audio(a: &[i16], b: &[i16]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a.is_empty() {
        return true;
    }
    let n = a.len() as f64;
    let mean_a = a.iter().map(|v| f64::from(*v)).sum::<f64>() / n;
    let mean_b = b.iter().map(|v| f64::from(*v)).sum::<f64>() / n;
    let mut cov = 0f64;
    let mut var_a = 0f64;
    let mut var_b = 0f64;
    for (&x, &y) in a.iter().zip(b) {
        let x = f64::from(x) - mean_a;
        let y = f64::from(y) - mean_b;
        cov += x * y;
        var_a += x * x;
        var_b += y * y;
    }
    if var_a <= 1. || var_b <= 1. {
        return var_a <= 1. && var_b <= 1.;
    }
    cov.abs() / (var_a * var_b).sqrt() >= CORRELATION
}

/// Check stream identity and duration in both banks before decoding. Copy the
/// original Opus index with each candidate so VODKA can match the unmodified game.
fn compare_stream(
    job: &Job,
    row: &RowInfo,
    original: &[u8],
    foreign: &[u8],
) -> Result<Option<Pending>> {
    let stream = u32::from_str_radix(&row.stream, 16)?;
    let source = awc::parse(original, stream, row.samples).context("Оригинал")?;
    let replacement = awc::parse(foreign, stream, row.samples).context("Чужой пак")?;
    if source == replacement {
        return Ok(None);
    }
    let a = crate::chase::decode_mono(&source, row.samples)?;
    let pcm = crate::chase::decode_mono(&replacement, row.samples)?;
    if same_audio(&a, &pcm) {
        return Ok(None);
    }
    let metrics = audio::measure(&pcm);
    let ready = job.ready.join(format!("{}.wav", row.id));
    let index = job.ready.join(format!("{}.json", row.id));
    let bytes = audio::encoded(&pcm)?;
    let take_id = blake3::hash(&bytes).to_hex()[..32].to_owned();
    if job.stage {
        let record = awc::Record::from_packets(&row.id, row.samples, &source);
        fs::write(&index, serde_json::to_vec(&record)?)?;
        fs::write(&ready, bytes)?;
    }
    Ok(Some(Pending {
        row: row.clone(),
        take_id,
        ready,
        index,
        metrics,
    }))
}

pub(super) fn process_container(job: &Job) -> Result<Outcome> {
    let mut outcome = Outcome::default();
    const MAX_CONTAINER: u64 = 256 << 20;
    let original = voice_live::bounded(&job.original, MAX_CONTAINER)
        .with_context(|| format!("Проверь {}", job.original.display()))?;
    let foreign = voice_live::bounded(&job.foreign, MAX_CONTAINER)
        .with_context(|| format!("Проверь {}", job.foreign.display()))?;
    ensure!(
        original.starts_with(b"ADAT") && foreign.starts_with(b"ADAT"),
        "Нет заголовка ADAT"
    );
    if original == foreign {
        outcome.unchanged = job.rows.len();
        return Ok(outcome);
    }
    outcome.changed = 1;
    for row in &job.rows {
        match compare_stream(job, row, &original, &foreign) {
            Ok(None) => outcome.unchanged += 1,
            Ok(Some(item)) if item.metrics.peak <= -50. => {
                outcome.silent += 1;
                outcome
                    .errors
                    .push(format!("{}: тишина вместо речи", row.label));
            }
            Ok(Some(item)) => outcome.pending.push(item),
            Err(error) => {
                outcome.failed += 1;
                outcome
                    .errors
                    .push(format!("{} ({}): {error:#}", row.label, row.stream));
            }
        }
    }
    Ok(outcome)
}
