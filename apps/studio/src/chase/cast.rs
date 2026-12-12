use super::*;
use serde_json::{Value, json};
use voice_analysis::similarity::{cosine, embedding};
use voice_providers::eleven;

pub(super) fn profile(cfg: &Config, dir: &Path) -> Result<()> {
    ensure!(
        !dir.join("voice.json").exists() && !dir.join("upload.pending").exists(),
        "Голос уже зарегистрирован"
    );
    let mut list = vec![];
    let mut source = None;
    for s in BufReader::new(File::open(dir.join("subset.tsv"))?)
        .lines()
        .skip(1)
        .take(10000)
    {
        let s = s?;
        let row = Entry::parse(&s)?;
        let key = if dispatch(row.bank) {
            row.bank.to_owned()
        } else {
            format!("{}/{}", row.bank, row.container)
        };
        if let Some(ref src) = source {
            ensure!(src == &key, "Разные контейнеры")
        } else {
            source = Some(key)
        }
        if !(67200..=240000).contains(&row.samples) {
            continue;
        }
        let path = dir.join(format!(
            "wav/{}{}.wav",
            row.id,
            if dispatch(row.bank) { ".radio" } else { "" }
        ));
        let text = fs::read_to_string(path.with_extension("txt"))?;
        if text.split_whitespace().count() < 4 {
            continue;
        }
        let a = audio::read(&path)?;
        let m = audio::measure(&a);
        if m.peak > -0.02 || m.rms < -43. || m.lead_ms + m.tail_ms > 600 {
            continue;
        }
        let (v, _, _) = embedding(&cfg.root, &path)?;
        list.push((row.id.to_owned(), text, v, path));
        if list.len() == 96 {
            break;
        }
    }
    ensure!(list.len() >= 8, "Мало записей ({})", list.len());
    let mut means = vec![];
    for a in &list {
        let mut sum = 0.;
        for b in &list {
            sum += cosine(&a.2, &b.2)?
        }
        means.push((sum - 1.) / (list.len() - 1) as f64);
    }
    let medoid = means
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap()
        .0;
    let mut order = vec![];
    for (i, a) in list.iter().enumerate() {
        order.push((i, cosine(&a.2, &list[medoid].2)?))
    }
    order.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut montage = vec![];
    let mut rows = vec![];
    println!(
        "{} записей, средний косинус к центру {:.3}",
        list.len(),
        means[medoid]
    );
    for (i, c) in order {
        if c < 0.50 || montage.len() > 48 * 48000 || rows.len() >= 24 {
            break;
        }
        let (id, t, _, p) = &list[i];
        let a = audio::read(p)?;
        let m = audio::measure(&a);
        let gain = 10f64.powf((-20. - m.rms).min(-2. - m.peak) / 20.);
        montage.extend(a.iter().map(|s| (*s as f64 * gain).round() as i16));
        montage.resize(montage.len() + 7200, 0);
        rows.push(json!({"id":id,"text":t,"cos":c}));
    }
    println!("Выбрано {} фраз · {} мс", rows.len(), montage.len() / 48);
    ensure!(
        rows.len() >= 7 && montage.len() >= 15 * 48000,
        "Недостаточно однородной речи"
    );
    let wav = dir.join("sample.wav");
    audio::write(&wav, &montage)?;
    let hash = blake3::hash(&fs::read(&wav)?).to_hex().to_string();
    voice_live::atomic(
        &dir.join("selection.json"),
        &serde_json::to_vec_pretty(
            &json!({"source":source,"rows":rows,"hash":hash,"mean":means[medoid]}),
        )?,
        true,
    )
}
pub(super) fn clone(cfg: &Config, dir: &Path, name: &str) -> Result<()> {
    let selection: Value = serde_json::from_slice(&fs::read(dir.join("selection.json"))?)?;
    let data = fs::read(dir.join("sample.wav"))?;
    ensure!(selection["hash"] == blake3::hash(&data).to_hex().as_str());
    let path = dir.join("voice.json");
    ensure!(!path.try_exists()?, "Голос уже сохранён");
    let title = format!("VIctory Chase {name}");
    let voices = eleven::list()?;
    ensure!(
        voices["more"] != true
            && !voices["voices"]
                .as_array()
                .context("Нет списка")?
                .iter()
                .any(|v| v["name"] == title),
        "Проверь голоса"
    );
    let mut marker = File::create_new(dir.join("upload.pending"))
        .context("Загрузка уже начата, сверь результат в ElevenLabs")?;
    marker.write_all(selection["hash"].as_str().unwrap().as_bytes())?;
    marker.sync_all()?;
    let mut v = eleven::create_voice(
        &cfg.root,
        &json!({"action":"clone","confirmed":true,"consent":true,"name":title}),
        Some(&data),
    )?;
    v["hash"] = selection["hash"].clone();
    v["source"] = selection["source"].clone();
    v["profile"] = json!(format!("chase:{name}"));
    voice_live::atomic(&path, &serde_json::to_vec_pretty(&v)?, false)?;
    fs::rename(dir.join("upload.pending"), dir.join("upload.done"))?;
    eleven::check_receipt(&v)?;
    println!("{title} · готов");
    Ok(())
}
