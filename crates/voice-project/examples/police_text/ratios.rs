//! Use distances from Match32 only for aggregate price sensitivity.
//! The nearest English candidate never replaces a transcript.
use super::*;

#[derive(Default, Clone, Copy, serde::Serialize)]
struct Totals {
    rows: u32,
    en_chars: u32,
    ru_chars: u32,
    en_letters: u32,
    ru_letters: u32,
}
impl Totals {
    fn record(&mut self, en: &str, ru: &str) {
        self.rows += 1;
        self.en_chars += en.chars().count() as u32;
        self.ru_chars += ru.chars().count() as u32;
        self.en_letters += en.chars().filter(|c| c.is_alphabetic()).count() as u32;
        self.ru_letters += ru.chars().filter(|c| c.is_alphabetic()).count() as u32;
    }
    fn summary(&self) -> Value {
        let mut v = json!(self);
        if self.en_chars > 0 {
            v["ru_per_en"] = json!(f64::from(self.ru_chars) / f64::from(self.en_chars));
        }
        v
    }
}

pub(super) fn measure(
    root: &Path,
    heli: Option<&Path>,
    cues: &HashMap<String, sources::Cue>,
) -> Result<Value> {
    let center = root.join("speechmap/center-text-0-fuzzy32.tsv");
    let mut result = json!({});
    let mut totals = [Totals::default(); 4];
    let summarize = |parts: &[Totals; 4]| {
        if heli.is_none() {
            return json!({"asr_all":parts[0].summary()});
        }
        json!({
            "asr_all":parts[0].summary(),"nearest_d0_gap2":parts[1].summary(),
            "nearest_d1_gap2":parts[2].summary(),"nearest_d2_gap2":parts[3].summary(),
        })
    };
    for (job, group, file) in [
        ("center", "central", heli.map(|_| center.as_path())),
        ("heli", "heli", heli),
    ] {
        let mut samples = [Totals::default(); 4];
        for cue in cues
            .values()
            .filter(|cue| cue.job == job && !cue.ru.is_empty())
        {
            ensure!(!cue.en.is_empty());
            samples[0].record(&cue.en, &cue.ru);
            totals[0].record(&cue.en, &cue.ru);
        }
        let Some(file) = file else {
            result[group] = summarize(&samples);
            continue;
        };
        let mut by_stream = HashMap::new();
        for row in tsv(
            &root.join("jobs").join(job).join("text-0.tsv"),
            "id\tstream\tms\ttext",
        )?
        .lines()
        {
            let row = row?;
            let [id, stream, ms, _] = fields(&row)?;
            let cue = cues.get(id).context("ASR sample missing from job")?;
            ensure!(
                cue.job == job
                    && by_stream
                        .insert(stream.to_owned(), (ms.to_owned(), cue))
                        .is_none()
            );
        }
        for row in tsv(file, "stream\tms\tasr\tnearest\tdist\tsecond\tdist2")?.lines() {
            let row = row?;
            let [stream, ms, asr, nearest, d, second, d2] = fields(&row)?;
            let (duration, cue) = by_stream
                .remove(stream)
                .context("Unknown or duplicate fuzzy stream")?;
            ensure!(
                ms == duration && cue.en == asr.trim(),
                "Wrong clock or ASR in {job} {stream}"
            );
            let d: u32 = d.parse()?;
            let d2: u32 = d2.parse()?;
            ensure!(d2 >= d && !nearest.is_empty() && second != nearest);
            if cue.ru.is_empty() {
                continue;
            }
            for sample in [&mut samples, &mut totals] {
                if d2 - d >= 2 {
                    for (n, item) in sample[1..].iter_mut().enumerate() {
                        if d <= n as u32 {
                            item.record(nearest, &cue.ru);
                        }
                    }
                }
            }
        }
        ensure!(by_stream.is_empty(), "Missing fuzzy matches for {job}");
        result[group] = summarize(&samples);
    }
    result["combined"] = summarize(&totals);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn price_uses_unicode_characters_including_spaces_and_ratio_of_sums() {
        let mut totals = Totals::default();
        totals.record("OK", "Да.");
        totals.record("Car 1!", "Авто 1!");
        let result = totals.summary();
        assert_eq!(result["en_chars"], 8);
        assert_eq!(result["ru_chars"], 10);
        assert_eq!(result["ru_letters"], 6);
        assert_eq!(result["ru_per_en"], 1.25);
    }

    #[test]
    fn pipeline_pricing_does_not_depend_on_fuzzy_matches() -> Result<()> {
        let cue = sources::Cue {
            job: "center".into(),
            en: "Name".into(),
            ru: "Имя".into(),
            ..Default::default()
        };
        let data = measure(Path::new(""), None, &HashMap::from([("id".into(), cue)]))?;
        assert_eq!(data["central"]["asr_all"]["ru_per_en"], 0.75);
        assert_eq!(data["combined"]["asr_all"]["rows"], 1);
        assert!(data["combined"].get("nearest_d0_gap2").is_none());
        Ok(())
    }
}
