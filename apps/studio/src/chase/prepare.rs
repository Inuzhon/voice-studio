use super::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use voice_live::atomic;
use voice_providers::eleven;

fn kind(bank: &str, text: &str, tag: &str) -> &'static str {
    if matches!(bank, "0xd22595cd38f2e2ed" | "0x8d69c701181f6777")
        || [
            "dispatch",
            "officer down",
            "units",
            "subject",
            "backup",
            "suspect",
            "pursuit",
        ]
        .iter()
        .any(|w| text.contains(w))
    {
        "radio"
    } else if matches!(tag, "stern" | "shouts" | "angry") {
        "command"
    } else {
        "patrol"
    }
}
pub(super) fn plan(cfg: &Config, name: &str, jobs: &[String]) -> Result<()> {
    let dest = cfg.root.join("acting").join(name);
    ensure!(
        !jobs.is_empty()
            && !dest.join("plan.json").try_exists()?
            && !dest.join("takes").try_exists()?,
        "Укажи новый план и подборки"
    );
    let root = cfg.root.join("chase");
    let path = root.join("localized.tsv");
    let header = BufReader::new(File::open(&cfg.index)?)
        .lines()
        .next()
        .context("Пустой каталог")??;
    let mut tsv = if path.try_exists()? {
        fs::read_to_string(&path)?
    } else {
        format!("{}\n", header.trim_start_matches('\u{feff}'))
    };
    let old = tsv.clone();
    let mut known = old
        .lines()
        .skip(1)
        .map(|s| Ok((s.split('\t').nth(3).context("Проверь каталог")?, s)))
        .collect::<Result<HashMap<_, _>>>()?;
    let mut seen = HashSet::new();
    let mut trials = vec![];
    let mut cost = 0;
    for job in jobs {
        ensure!(valid_role(job));
        let dir = root.join("jobs").join(job);
        let receipt = dir.join("voice.json");
        let (voice, profile) = if receipt.try_exists()? {
            let v: Value = serde_json::from_slice(&fs::read(receipt)?)?;
            eleven::check_receipt(&v)?;
            (
                crate::arg(&v, "id")?.to_owned(),
                crate::arg(&v, "profile")?.to_owned(),
            )
        } else {
            let premade = fs::read_to_string(dir.join("premade.txt"))?;
            let list = eleven::list()?;
            let v = list["voices"]
                .as_array()
                .context("Нет голосов")?
                .iter()
                .find(|v| v["name"] == premade.trim() && v["category"] == "premade")
                .context("Нет готового голоса")?;
            (crate::arg(v, "id")?.to_owned(), String::new())
        };
        let mut translations = HashMap::new();
        for line in fs::read_to_string(dir.join("ru.tsv"))?
            .trim_start_matches('\u{feff}')
            .lines()
            .filter(|s| !s.trim().is_empty())
        {
            let parts = line.split('\t').collect::<Vec<_>>();
            let [stream, ru, tag] = parts.as_slice() else {
                bail!("Проверь {line}")
            };
            ensure!(
                !ru.trim().is_empty()
                    && ru.len() <= 500
                    && matches!(
                        *tag,
                        "urgent"
                            | "stern"
                            | "serious"
                            | "shouts"
                            | "angry"
                            | "calm"
                            | "nervous"
                            | "-"
                    )
                    && translations
                        .insert(
                            stream.to_string(),
                            (
                                ru.to_string(),
                                if *tag == "-" {
                                    String::new()
                                } else {
                                    tag.to_string()
                                }
                            )
                        )
                        .is_none(),
                "Проверь {line}"
            );
        }
        let mut streams = HashSet::new();
        for s in fs::read_to_string(dir.join("subset.tsv"))?.lines().skip(1) {
            let r = Entry::parse(s)?;
            let stream = format!("{:08X}", r.stream);
            ensure!(
                streams.insert(stream.clone()),
                "Неоднозначный поток {stream}"
            );
            let Some((ru, tag)) = translations.remove(&stream) else {
                continue;
            };
            ensure!(seen.insert(r.id.to_owned()), "Повтор {}", r.id);
            let audio = dir.join(format!("wav/{}.wav", r.id));
            let en = fs::read_to_string(audio.with_extension(if dispatch(r.bank) {
                "radio.txt"
            } else {
                "txt"
            }))?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
            let group = kind(r.bank, &en, &tag);
            let label = r.label();
            let line = format!(
                "single\t{}\t{stream}\t{label}\t{job}\t{ru}\t{en}\taudio.rpf\taudio/sfx/chase/{group}/{}\t{}.awc\t{}/{}\t{}\tOpus-mono\t{}",
                r.wave(),
                r.bank,
                r.container,
                r.bank,
                r.container,
                r.streams,
                r.samples
            );
            if let Some(existing) = known.remove(label.as_str()) {
                ensure!(existing == line, "Конфликт {label}")
            } else {
                tsv.push_str(&line);
                tsv.push('\n')
            }
            let target = cfg.root.join("clips").join(r.id).join("original.wav");
            ensure!(audio::read(&audio)?.len() == r.samples as usize);
            let bytes = fs::read(audio)?;
            if target.try_exists()? {
                ensure!(bytes == fs::read(target)?)
            } else {
                atomic(&target, &bytes, false)?
            }
            cost += voice_providers::prompt(&ru, &tag).chars().count();
            trials.push(json!({"key":format!("police-{}",r.id),"id":r.id,"role":job,"voice":voice,"profile":profile,"text":ru,"tag":tag,"mode":"police","tuning":{"stability":50,"similarity":95,"seed":10721}}));
        }
        ensure!(translations.is_empty(), "Проверь потоки {job}");
    }
    ensure!(!trials.is_empty());
    if path.try_exists()? {
        ensure!(fs::read_to_string(&path)? == old);
        atomic(&dest.join("previous.tsv"), old.as_bytes(), false)?
    }
    atomic(&path, tsv.as_bytes(), true)?;
    atomic(
        &dest.join("plan.json"),
        &serde_json::to_vec_pretty(&trials)?,
        false,
    )?;
    println!("{} реплик · {} символов", trials.len(), cost);
    Ok(())
}
