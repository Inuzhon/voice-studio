//! Paired follow-up on failed line renders. The original pair stays in place.
use super::{Row, SEED, Settings, THREADS, asr, publish, render};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn normalize(v: &mut [f32]) -> Result<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(norm.is_finite() && norm > 0.0, "Пустой вектор");
    for x in v {
        *x /= norm;
    }
    Ok(norm)
}

fn mect(path: &Path) -> Result<(Vec<u8>, Vec<f32>)> {
    let mut data = fs::read(path)?;
    ensure!(
        data.starts_with(b"\x93NUMPY\x01\x00")
            && data.len() == 896
            && u16::from_le_bytes([data[8], data[9]]) == 118
            && std::str::from_utf8(&data[10..128])?.contains("'<f4'"),
        "Неверный NPY"
    );
    let v = data[128..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|x| f32::from_le_bytes(*x))
        .collect();
    data.truncate(128);
    Ok((data, v))
}

fn mean(paths: &[PathBuf]) -> Result<Vec<f32>> {
    ensure!(!paths.is_empty());
    let mut total = vec![0f32; 192];
    for path in paths {
        let (_, mut vector) = mect(path)?;
        normalize(&mut vector)?;
        for (sum, x) in total.iter_mut().zip(vector) {
            *sum += x / paths.len() as f32;
        }
    }
    Ok(total)
}

// The original norm stays. Translation by a difference of means is an experiment:
// recording conditions and timbre may transfer along with the language.
fn shift(input: &Path, out: &Path, offset: &[f32]) -> Result<()> {
    let (mut data, mut v) = mect(input)?;
    let norm = normalize(&mut v)?;
    for (x, d) in v.iter_mut().zip(offset) {
        *x += d;
    }
    normalize(&mut v)?;
    for x in v {
        data.extend((x * norm).to_le_bytes());
    }
    if out.exists() {
        ensure!(fs::read(out)? == data, "Изменился экспериментальный вектор");
    } else {
        publish(out, &data)?;
    }
    Ok(())
}

fn direction(root: &Path, output: &Path, originals: &[PathBuf]) -> Result<Vec<f32>> {
    let model = root.join("zonos");
    let mut ru = Vec::new();
    for stem in ["sample", "sample-seed3", "sample-seed7", "sample-serene"] {
        let wav = model.join(format!("{stem}.wav"));
        let phrase = "Хорошо. Да, я поняла.";
        if !asr::transcribe(&root.join("gigaam"), &wav, phrase)?.exact {
            continue;
        }
        let path = output.join(format!("{}.npy", blake3::hash(&fs::read(&wav)?)));
        if !path.exists() {
            let tmp = tempfile::tempdir_in(output)?;
            let file = tmp.path().join("v.npy");
            let status = Command::new(model.join("build/Release/spk-encoder-cli.exe"))
                .env("SPK_THREADS", THREADS)
                .arg(model.join("model/gguf/spk-encoder.gguf"))
                .arg("--audio")
                .arg(&wav)
                .arg(&file)
                .arg("--cpu")
                .output()?;
            ensure!(status.status.success(), "Нет вектора {stem}");
            publish(&path, &fs::read(file)?)?;
        }
        println!("Опорная запись {stem}");
        ru.push(path);
    }
    Ok(mean(&ru)?
        .iter()
        .zip(mean(originals)?)
        .map(|(r, e)| r - e)
        .collect())
}

fn errors(expected: &[String], heard: &[String]) -> usize {
    let mut costs: Vec<usize> = (0..=heard.len()).collect();
    for (i, w) in expected.iter().enumerate() {
        let mut diagonal = costs[0];
        costs[0] = i + 1;
        for (j, h) in heard.iter().enumerate() {
            let value = (diagonal + usize::from(w != h)).min(1 + costs[j].min(costs[j + 1]));
            diagonal = std::mem::replace(&mut costs[j + 1], value);
        }
    }
    costs[heard.len()]
}

fn score(giga: &Path, wav: &Path, row: &Row, reference: &[f32]) -> Result<Value> {
    let mut reader = hound::WavReader::open(wav)?;
    let seconds = reader.duration() as f64 / reader.spec().sample_rate as f64;
    let peak = reader
        .samples::<i16>()
        .try_fold(0u16, |peak, s| s.map(|x| peak.max(x.unsigned_abs())))?;
    let expected = asr::words(&row.text);
    let heard = if seconds < 0.25 || peak < 100 {
        String::new()
    } else {
        match asr::transcribe(giga, wav, &row.text) {
            Ok(t) => t.text,
            Err(e) if e.to_string() == "GigaAM не обнаружил речь" => String::new(),
            Err(e) => return Err(e),
        }
    };
    let similarity = if !heard.is_empty() {
        let mut v = asr::vector(giga, wav)?;
        ensure!(v.len() == reference.len());
        normalize(&mut v)?;
        Some(reference.iter().zip(v).map(|(a, b)| a * b).sum::<f32>())
    } else {
        None
    };
    Ok(
        json!({"actor":row.actor,"id":row.id,"heard":heard,"seconds":seconds,"peak":peak,"cosine":similarity,
        "word_count":expected.len(),"errors": errors(&expected,&asr::words(&heard))}),
    )
}

pub(super) fn experiment(root: &Path, tests: &[Row]) -> Result<()> {
    let base = root.join("cast100/zonos");
    let output = base.join("retry");
    let giga = root.join("gigaam");
    let mut groups = BTreeMap::<&str, Vec<(u8, usize)>>::new();
    let mut originals = Vec::new();
    for (i, row) in tests.iter().enumerate() {
        let id = &row.id;
        ensure!(
            ["line", "fixed"]
                .iter()
                .all(|m| base.join(format!("{m}/{id}.wav")).is_file()),
            "Серия не завершена"
        );
        let hash = blake3::hash(&fs::read(&row.wav)?);
        originals.push(base.join(format!("emb/{hash}.npy")));
        let info: Value =
            serde_json::from_slice(&fs::read(base.join(format!("info/line/{id}.json")))?)?;
        let measured = root.join(format!("cast100/metrics/zonos/line/{id}/result.json"));
        let group = groups.entry(&row.actor).or_default();
        let rank = if info["suspect"] == true {
            0
        } else if group.iter().filter(|(rank, _)| *rank == 1).count() < 2 {
            let text = if measured.is_file() {
                let data: Value = serde_json::from_slice(&fs::read(measured)?)?;
                data["heard"].as_str().unwrap_or("").to_owned()
            } else {
                let wav = base.join(format!("line/{id}.wav"));
                match asr::transcribe(&giga, &wav, &row.text) {
                    Ok(t) => t.text,
                    Err(e) if e.to_string() == "GigaAM не обнаружил речь" => {
                        String::new()
                    }
                    Err(e) => return Err(e),
                }
            };
            if text.chars().any(|c| c.is_ascii_alphabetic()) {
                1
            } else if errors(&asr::words(&row.text), &asr::words(&text)) >= 2 {
                2
            } else {
                3
            }
        } else {
            3
        };
        if rank < 3 {
            group.push((rank, i));
        }
    }
    let mut selected = Vec::new();
    for (actor, mut group) in groups {
        group.sort();
        ensure!(group.len() >= 2, "Недостаточно неудачных дублей {actor}");
        selected.push(group[0].1);
        selected.push(
            group[1..]
                .iter()
                .find(|(rank, _)| *rank == 1)
                .unwrap_or(&group[1])
                .1,
        );
    }
    fs::create_dir_all(&output)?;
    let offset = direction(root, &output, &originals)?;
    let half = offset.iter().map(|value| value * 0.5).collect::<Vec<_>>();
    let mut results = Vec::new();
    for i in selected {
        let row = &tests[i];
        let id = &row.id;
        let mut reference = asr::vector(&giga, &row.wav)?;
        normalize(&mut reference)?;
        let corrected = output.join(format!("{id}.npy"));
        shift(&originals[i], &corrected, &offset)?;
        let middle = output.join(format!("{id}-half.npy"));
        shift(&originals[i], &middle, &half)?;
        for (name, seed, cfg, embedding) in [
            ("line", SEED, "1", &originals[i]),
            ("seed3", "3", "1", &originals[i]),
            ("cfg055", SEED, "0.55", &originals[i]),
            ("ru050", SEED, "1", &middle),
            ("ru", SEED, "1", &corrected),
        ] {
            let dir = if name == "line" { &base } else { &output };
            if name != "line" {
                fs::create_dir_all(dir.join(name))?;
                fs::create_dir_all(dir.join("info").join(name))?;
                let settings = Settings {
                    name,
                    seed,
                    cfg,
                    embedding: Some(embedding.clone()),
                };
                render(&root.join("zonos"), dir, settings, row, row)?;
            }
            let wav = dir.join(name).join(format!("{id}.wav"));
            let mut metric =
                score(&giga, &wav, row, &reference).with_context(|| format!("{id} {name}"))?;
            metric["mode"] = json!(name);
            println!("{metric}");
            results.push(metric);
        }
    }
    let data = serde_json::to_vec_pretty(&results)?;
    let file = output.join(format!("results-{}.json", blake3::hash(&data)));
    if !file.exists() {
        publish(&file, &data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_all_deletions_insertions_and_substitutions() {
        let target = asr::words("Пойдём, я покажу!");
        assert_eq!(errors(&target, &[]), 3);
        assert_eq!(errors(&target, &asr::words("пойдем я покажу")), 0);
        assert_eq!(errors(&target, &asr::words("пойдем покажу")), 1);
        assert_eq!(errors(&target, &asr::words("пойдем я покажу всё")), 1);
        assert_eq!(errors(&target, &asr::words("пойдем ты покажешь")), 2);
    }

    #[test]
    fn shifted_mect_preserves_norm_and_header() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("input.npy");
        let out = dir.path().join("out.npy");
        let mut bytes = vec![0u8; 896];
        bytes[..10].copy_from_slice(b"\x93NUMPY\x01\x00\x76\x00");
        bytes[10..15].copy_from_slice(b"'<f4'");
        bytes[128..132].copy_from_slice(&2f32.to_le_bytes());
        fs::write(&input, &bytes)?;
        let mut off = vec![0f32; 192];
        off[1] = 1.0;
        shift(&input, &out, &off)?;
        let (header, mut vector) = mect(&out)?;
        assert_eq!(header, &bytes[..128]);
        assert_eq!(vector[0], vector[1]);
        assert!((normalize(&mut vector)? - 2.).abs() < 1e-5);
        assert_eq!(fs::read(input)?, bytes);
        Ok(())
    }
}
