//! ElevenLabs casting. A project path, the actor profile and the game WAV stay local.
use super::owner;
use crate::{arg, audio, profiles, similarity, studio::Studio, team::Author};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use voice_providers::eleven;

pub fn preview(author: &Author, id: &str) -> Result<Vec<u8>> {
    owner(author)?;
    eleven::preview(id)
}

fn score(st: &Studio, v: &Value, bytes: &[u8]) -> Result<Value> {
    ensure!(bytes.len() <= 8 * 1024 * 1024, "Демо больше 8 МиБ");
    let dir = tempfile::tempdir_in(&st.config.root)?;
    let wav = dir.path().join("demo.wav");
    super::decode(bytes, "mp3", &wav)?;
    let pcm = audio::read(&wav)?;
    if pcm.len() > 48000 * 30 {
        audio::write(&wav, &pcm[..48000 * 30])?
    }
    let reference = v["reference"].as_str().unwrap_or("");
    if reference.starts_with("profile:") {
        let m = profiles::assess(st, reference, &wav)?;
        return Ok(json!({"percent":m.percent,"warning":m.warning}));
    }
    let original = st.original(arg(v, "id")?)?;
    let (a, duration, _) = similarity::embedding(&st.config.root, &original)?;
    let (b, _, _) = similarity::embedding(&st.config.root, &wav)?;
    let score = (similarity::cosine(&a, &b)?.max(0.) * 1000.).round() / 10.;
    Ok(
        json!({"percent":score,"warning":(duration<2000).then_some("Меньше двух секунд речи в оригинале. Для надёжности выбери профиль.")}),
    )
}
pub fn api(st: &Studio, author: &Author, v: &Value, file: Option<Vec<u8>>) -> Result<Value> {
    owner(author)?;
    match arg(v, "action")? {
        "list" => eleven::list(),
        "quota" => eleven::quota(),
        "score" => score(st, v, file.as_deref().context("Нужно демо")?),
        _ => eleven::create_voice(&st.config.root, v, file.as_deref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_requires_owner_access() {
        let guest = Author {
            id: "guest".into(),
            name: "Тест".into(),
            role: "editor".into(),
        };
        assert!(preview(&guest, "voice").is_err());
    }

    #[test]
    #[ignore = "Read-only integration check with explicit opt-in"]
    fn connected_account() -> Result<()> {
        if std::env::var("STUDIO_TEST_ELEVEN").as_deref() != Ok("1") {
            return Ok(());
        }
        let user = Author {
            id: "owner".into(),
            name: "Тест".into(),
            role: "owner".into(),
        };
        let result = eleven::list()?;
        let demos = result["voices"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["demo"] == true)
            .collect::<Vec<_>>();
        println!("{} playable links", demos.len());
        let mut ok = 0;
        for v in demos {
            if preview(&user, arg(v, "id")?).is_ok() {
                ok += 1
            }
        }
        println!("{ok} MP3");
        ensure!(ok > 0);
        Ok(())
    }
    #[test]
    #[ignore = "Local CPU comparison of stock demos. No synthesis or upload."]
    fn audition_main_roles() -> Result<()> {
        if std::env::var("STUDIO_TEST_ELEVEN").as_deref() != Ok("2") {
            return Ok(());
        }
        let config = crate::catalog::Config::load()?;
        let catalog = crate::catalog::Catalog::load(&config.index)?;
        let scratch = tempfile::tempdir_in(&config.root)?;
        let owner = Author {
            id: "owner".into(),
            name: "Тест".into(),
            role: "owner".into(),
        };
        let mut refs = vec![];
        for label in [
            "INT_PROLO_LI_STICKUP_1",
            "INT_PROLO_CIV_NO_01_L_08",
            "INT_PROLO_CIV_NO_01_L_09",
            "INT_PROLO_ES_REACT1_L_03",
            "INT_PROLO_SEECOP1_L_1",
            "INT_CHASE_ATPOS6_S_J_1",
            "INT_CHASE_GOTOPOS1_J_2",
            "INT_CHASE_GOTOPOS7_S_J_1",
            "INT_CHASE_GOTOPOS9_S_J_1",
            "INT_CHASE_ATPOS2_S_2_J_3",
        ] {
            let line = catalog
                .rows
                .iter()
                .find(|r| r.label == label && r.status == "single")
                .context("Нет оригинала")?;
            let wav = voice_core::archive::extract(
                &config.tools,
                &line.clip()?,
                &scratch.path().join(label),
            )?;
            let (vector, ms, _) = similarity::embedding(&config.root, &wav)?;
            println!("{label} {ms} ms");
            refs.push(vector);
        }
        for (i, j) in [(0, 0), (1, 1), (0, 1)] {
            let mut values = Vec::new();
            for a in 5 * i..5 * i + 5 {
                for b in 5 * j..5 * j + 5 {
                    if a < b {
                        values.push(similarity::cosine(&refs[a], &refs[b])?)
                    }
                }
            }
            values.sort_by(f64::total_cmp);
            let median = (values[(values.len() - 1) / 2] + values[values.len() / 2]) / 2.;
            println!("groups {i}/{j}: median {median:.3}");
        }
        let data = eleven::list()?;
        let mut ranks = [vec![], vec![]];
        for v in data["voices"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["category"] == "premade" && v["demo"] == true)
        {
            let demo = preview(&owner, arg(v, "id")?)?;
            let wav = scratch.path().join(format!("{}.wav", arg(v, "id")?));
            super::super::decode(&demo, "mp3", &wav)?;
            let vector = similarity::embedding(&config.root, &wav)?.0;
            for (i, group) in refs.as_chunks::<5>().0.iter().enumerate() {
                let mut values = group
                    .iter()
                    .map(|reference| similarity::cosine(reference, &vector))
                    .collect::<Result<Vec<_>>>()?;
                values.sort_by(f64::total_cmp);
                ranks[i].push((
                    (values[2].max(0.) * 1000.).round() as i32,
                    arg(v, "name")?.split(" - ").next().unwrap(),
                    arg(v, "id")?,
                ));
            }
        }
        for rank in &mut ranks {
            rank.sort_by_key(|x| std::cmp::Reverse(x.0));
            println!("{} demos, top {:?}", rank.len(), &rank[..rank.len().min(4)]);
        }
        Ok(())
    }
}
