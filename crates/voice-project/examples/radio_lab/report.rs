use super::*;
use voice_analysis::delivery::edits;
use voice_core::audio;
use voice_speech::asr::words;

fn value(v: &Value, key: &str) -> f64 {
    v[key].as_f64().unwrap_or_default()
}
fn quantile(mut data: Vec<f64>, p: f64) -> Option<f64> {
    if data.is_empty() {
        return None;
    }
    data.sort_by(f64::total_cmp);
    Some(data[((data.len() as f64 * p).ceil() as usize).saturating_sub(1)])
}
fn passes(row: &Value, method: &str) -> bool {
    let t = &row[format!("{method}_metrics")];
    t["wer"].as_f64() == Some(0.)
        && t["speed"].as_f64().is_some_and(|s| s <= 1.25)
        && (method == "whole" || value(row, "risk") < 0.25)
}
// A suppressed click does not repair sentence-final pitch on a location prefix.
// Classify the translator's punctuation, before the TTS inserts full stops.
fn boundary(parts: &[String]) -> &'static str {
    if parts.len() < 2 {
        "single"
    } else if parts[..parts.len() - 1]
        .iter()
        .all(|s| s.ends_with(['.', '!', '?', '…']))
    {
        "sentence"
    } else {
        "internal"
    }
}
fn prefer(row: &Value) -> &'static str {
    if passes(row, "whole") {
        "whole"
    } else if passes(row, "assembled")
        && matches!(row["boundary"].as_str(), Some("sentence" | "single"))
    {
        "assembled"
    } else {
        "review"
    }
}
fn stats(rows: &[&Value], method: &str) -> Value {
    let mut exact = 0;
    let mut errors = 0;
    let mut count = 0;
    let mut speed = vec![];
    let mut cos = vec![];
    let mut timing = vec![];
    let mut suitable = 0;
    let mut faster = 0;
    for &r in rows {
        let d = &r[format!("{method}_metrics")];
        let reference = words(r["ru"].as_str().unwrap());
        let hypothesis = words(d["text"].as_str().unwrap());
        count += reference.len();
        errors += edits(&reference, &hypothesis);
        exact += usize::from(hypothesis == reference);
        let s = value(d, "speed");
        speed.push(s);
        faster += usize::from(s > 1.25);
        if let Some(v) = d["cosine"].as_f64() {
            cos.push(v);
        }
        timing.push(value(d, "timing"));
        suitable += usize::from(passes(r, method));
    }
    json!({"count":rows.len(),"exact":exact,"edits":errors,"words":count,"wer":errors as f64/count.max(1) as f64,
        "speed_median":quantile(speed.clone(),0.5),"speed_p95":quantile(speed,0.95),"fast":faster,
        "cosine_n":cos.len(),"cosine_median":quantile(cos,0.5),"timing_median":quantile(timing,0.5),
        "eligible":suitable})
}
fn compare(rows: &[&Value]) -> Value {
    let mut both = 0;
    let mut whole_only = 0;
    let mut mix_only = 0;
    let mut neither = 0;
    let mut tone_switch = 0;
    let mut joined = vec![];
    let mut repeated = HashMap::<String, usize>::new();
    for &r in rows {
        match (passes(r, "whole"), passes(r, "assembled")) {
            (true, true) => both += 1,
            (true, false) => whole_only += 1,
            (false, true) => mix_only += 1,
            (false, false) => neither += 1,
        }
        let parts = r["parts"].as_array().unwrap();
        tone_switch += usize::from(parts.windows(2).any(|p| p[0]["tone"] != p[1]["tone"]));
        for p in parts {
            *repeated
                .entry(p["key"].as_str().unwrap().to_string())
                .or_default() += 1;
        }
        joined.extend(r["joins"].as_array().unwrap());
    }
    let metric = |key: &str| joined.iter().map(|j| value(j, key)).collect::<Vec<_>>();
    json!({"count":rows.len(),"whole":stats(rows,"whole"),"assembled":stats(rows,"assembled"),
        "both":both,"whole_only":whole_only,"assembled_only":mix_only,"neither":neither,
        "mixed_tones":tone_switch,"selected_fragments":repeated.values().sum::<usize>(),"selected_unique":repeated.len(),
        "seams":{"n":joined.len(),"risk_p95":quantile(metric("risk"),0.95),"risk_max":quantile(metric("risk"),1.),
            "jump_max":quantile(metric("jump"),1.),"local_peak_max":quantile(metric("edge_peak"),1.),
            "review":joined.iter().filter(|j|value(j,"risk")>=0.25).count(),"gap_median":quantile(metric("gap_ms"),0.5)}})
}
fn clean(text: &str) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.starts_with(['=', '+', '-', '@']) {
        format!("'{t}")
    } else {
        t
    }
}
pub fn emit(
    run: &Path,
    lines: &[Line],
    v: &record::Voices,
    edition: &str,
    name: &str,
    partial: bool,
) -> Result<()> {
    ensure!(edition.starts_with("ab-") && key(edition) && key(name));
    let dir = sub(run, edition)?;
    let dest = dir.join(name);
    ensure!(!dest.try_exists()?, "Выберите новое имя отчёта");
    let mut rows = vec![];
    let mut tsv = String::from(
        "id\tgroup\tplays\tms\tparts\tjoins\twhole_wer\tassembled_wer\twhole_speed\tassembled_speed\trisk\tcheck_first\tru\twhole_asr\tassembled_asr\treason\tboundary\n",
    );
    let mut checked = HashSet::new();
    let mut pair_keys = HashSet::new();
    let mut picked = HashSet::new();
    for line in lines {
        let file = dir.join("audit").join(format!("{}.json", line.id));
        if partial && !file.exists() {
            continue;
        }
        let mut row: Value = parse(&file)?;
        row["boundary"] = json!(boundary(&line.parts));
        row["check_first"] = json!(prefer(&row));
        ensure!(
            row["id"] == line.id
                && row["ru"] == line.ru
                && row["whole_key"] == record::Job::whole(v, line).key
        );
        let len = row["samples"].as_u64().context("Нет длины")? as usize;
        for kind in [
            "whole",
            "assembled",
            "originals",
            "tones/calm",
            "tones/urgent",
            "tones/serious",
        ] {
            let path = dir.join(kind).join(format!("{}.wav", line.id));
            ensure!(
                audio::read(&path)?.len() == len,
                "Изменилось окно для {}",
                line.id
            );
            if matches!(kind, "whole" | "assembled") {
                ensure!(digest(&fs::read(path)?) == row[format!("{kind}_metrics")]["hash"]);
            } else if kind == "originals" {
                let source = run.join(format!("originals/{}.wav", line.id));
                ensure!(
                    audio::read(&source)? == audio::read(&path)?,
                    "Изменился оригинал {}",
                    line.id
                );
            }
        }
        let parts = row["parts"].as_array().context("Нет фрагментов")?;
        ensure!(
            parts.len() == line.parts.len()
                && row["joins"]
                    .as_array()
                    .is_some_and(|j| j.len() + 1 == parts.len())
        );
        let mut include = |key: String| {
            if parts.len() > 1 {
                pair_keys.insert(key.clone());
            }
            checked.insert(key);
        };
        include(record::Job::whole(v, line).key);
        for (i, p) in parts.iter().enumerate() {
            let tone = p["tone"].as_str().context("Нет интонации")?;
            let k = record::Job::fragment(v, line, i, tone).key;
            ensure!(p["key"] == k);
            picked.insert(k);
            for t in TONES {
                include(record::Job::fragment(v, line, i, t).key);
            }
        }
        tsv.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{:.5}\t{:.5}\t{:.4}\t{:.4}\t{:.5}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            line.id,
            line.group,
            line.plays,
            line.ms,
            parts.len(),
            parts.len() - 1,
            value(&row, "whole_wer"),
            value(&row, "assembled_wer"),
            value(&row["whole_metrics"], "speed"),
            value(&row["assembled_metrics"], "speed"),
            value(&row, "risk"),
            prefer(&row),
            clean(&line.ru),
            clean(row["whole_asr"].as_str().unwrap_or("")),
            clean(row["assembled_asr"].as_str().unwrap_or("")),
            clean(row["reason"].as_str().unwrap_or("")),
            boundary(&line.parts)
        ));
        rows.push(row);
    }
    ensure!(!rows.is_empty());
    let map = record::ledger(run)?;
    let mut credits = 0_u64;
    let mut bank = 0_u64;
    let mut used = 0_u64;
    let mut whole = 0_u64;
    let mut n = 0;
    let (mut pair_whole, mut pair_bank) = (0_u64, 0_u64);
    for key in &checked {
        let paid = map.get(key).context("Нет квитанции")?;
        let cost = u64::from(paid.cost);
        if pair_keys.contains(key) {
            if paid.job.kind == "whole" {
                pair_whole += cost;
            } else {
                pair_bank += cost;
            }
        }
        credits += cost;
        if paid.job.kind == "whole" {
            whole += cost;
            n += 1;
        } else {
            bank += cost;
        }
        if picked.contains(key) {
            used += cost;
        }
    }
    let pairs = rows
        .iter()
        .filter(|r| r["status"] != "single")
        .collect::<Vec<_>>();
    let singles = rows
        .iter()
        .filter(|r| r["status"] == "single")
        .collect::<Vec<_>>();
    let all = rows.iter().collect::<Vec<_>>();
    let count = |field: &str, value: &str| rows.iter().filter(|r| r[field] == value).count();
    let rev = digest(&serde_json::to_vec(&rows)?);
    let summary = json!({"engine":"ElevenLabs · Eleven v4","revision":&rev[..16],"credits":credits,
        "whole_requests":n,"whole_cost":whole,"bank_cost":bank,"bank_requests":checked.len()-n,
        "selected_cost":used,"all":compare(&all),"pairs":compare(&pairs),"singles":compare(&singles),
        "pair_cost":{"whole":pair_whole,"bank":pair_bank},
        "boundaries":{"sentence":count("boundary","sentence"),"internal":count("boundary","internal")},
        "check_first":{"whole":count("check_first","whole"),"assembled":count("check_first","assembled"),"review":count("check_first","review")},
        "plays":rows.iter().filter_map(|r|r["plays"].as_u64()).sum::<u64>(),"partial":rows.len()!=lines.len()});
    println!("{}", serde_json::to_string(&summary["pairs"])?);
    let data =
        serde_json::to_string(&json!({"summary":summary,"rows":rows}))?.replace('<', "\\u003c");
    let html = include_str!("listen.html");
    ensure!(html.matches("/*DATA*/").count() == 1);
    let tmp = tempfile::tempdir_in(&dir)?;
    fs::write(
        tmp.path().join("index.html"),
        html.replace("/*DATA*/", &data),
    )?;
    fs::write(
        tmp.path().join("stats.json"),
        serde_json::to_vec_pretty(&summary)?,
    )?;
    fs::write(tmp.path().join("comparison.tsv"), tsv)?;
    fs::rename(tmp.path(), &dest)?;
    println!("{}", dest.join("index.html").display());
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_false_positive_for_good_click_but_cut_words() {
        let mut r = json!({"boundary":"sentence","whole_metrics":{"wer":0.1,"speed":1.1},"assembled_metrics":{"wer":0.0,"speed":1.1},"risk":0.0});
        assert_eq!(prefer(&r), "assembled");
        r["boundary"] = json!(boundary(&[
            "Новые данные.".into(),
            "Едет".into(),
            "на запад.".into()
        ]));
        assert_eq!(prefer(&r), "review");
        r["boundary"] = json!(boundary(&["Новые данные!".into(), "Едет на запад.".into()]));
        assert_eq!(prefer(&r), "assembled");
        r["assembled_metrics"]["wer"] = json!(0.01);
        assert_eq!(prefer(&r), "review");
        r["assembled_metrics"]["wer"] = json!(0.);
        r["risk"] = json!(0.26);
        assert_eq!(prefer(&r), "review");
        r["whole_metrics"]["wer"] = json!(0.);
        assert_eq!(prefer(&r), "whole");
    }
}
