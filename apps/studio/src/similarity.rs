pub use voice_analysis::similarity::{active, compare, cosine, embedding, warm_original};

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, Result};
    #[test]
    #[ignore = "Installed models and a studio line with takes"]
    fn local_match() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var_os("VOICE_STUDIO_DATA").unwrap());
        let project = crate::catalog::load_project(&root)?;
        let (id, entry) = project
            .iter()
            .find(|(_, e)| e.takes.len() >= 2)
            .context("Нужны два дубля")?;
        let dir = root.join("clips").join(id);
        let source = dir.join("original.wav");
        let s = compare(&root, &source, &source)?;
        assert_eq!(s.percent(), 100.);
        assert!(s.second.unwrap() > 0.99999);
        for take in &entry.takes {
            let s = compare(&root, &source, &dir.join(&take.id).join("ready.wav"))?;
            eprintln!("{} {s:?}", take.source);
            assert!(s.second.is_some());
        }
        Ok(())
    }
}
