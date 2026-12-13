use super::*;

pub(super) struct Task<'a> {
    pub root: &'a Path,
    pub dir: &'a Path,
    pub src: &'a source::Source,
    pub pcm: &'a [i16],
    pub gaps: &'a [Span],
    pub slots: &'a [Span],
    pub first: &'a asr::Transcript,
    pub target: &'a str,
}

// Word similarity alone can miss an omitted "не". An inexact transcript can
// only pass if recognition before/after is identical and the original matches
// the script closely. Never use a different reading to mask an existing error.
fn verdict(expected: &str, before: &str, after: &str) -> bool {
    let a = asr::words(after);
    let b = asr::words(before);
    !a.is_empty()
        && !expected.trim().is_empty()
        && (a == asr::words(expected) || (a == b && delivery::word_match(expected, after) >= 0.85))
}

impl Task<'_> {
    fn candidate(&self) -> Result<Option<(Vec<i16>, f64)>> {
        let ceiling = 1.25 / self.src.speed;
        if ceiling < 1. || self.slots.is_empty() {
            return Ok(None);
        }
        let mut words = self.first.words.clone();
        let mut short = pauses::compact(self.pcm, &mut words);
        short.resize(self.pcm.len(), 0);
        // Keep the natural pauses whenever possible. Compare alternate cuts
        // before time stretching, which is much more expensive than planning.
        for (samples, words) in [(self.pcm, &self.first.words), (short.as_slice(), &words)] {
            if let Some(plan) = pauses::plan(samples, words, self.slots, ceiling)
                && let Some((out, speed)) = pauses::render(self.dir, samples, plan, ceiling)?
            {
                return Ok(Some((out, speed * self.src.speed)));
            }
        }
        let (tight, cuts) = boundaries::tighter(self.pcm, &self.first.words);
        if let Some(plan) = pauses::fit_cuts(&tight, &cuts, self.slots, ceiling)
            && let Some((out, speed)) = pauses::render(self.dir, &tight, plan, ceiling)?
        {
            return Ok(Some((out, speed * self.src.speed)));
        }
        Ok(None)
    }

    pub fn fit(&self, row: &mut Value) -> Result<()> {
        let Some((mut pcm, speed)) = self.candidate()? else {
            row["reason"] = json!("Нужна более короткая запись или ручной монтаж");
            return Ok(());
        };
        ensure!(pcm.len() == self.pcm.len() && speed <= 1.250001);
        let levels = audio::measure(&pcm);
        let original = audio::measure(self.pcm);
        let db = (original.rms - levels.rms)
            .clamp(-3., 3.)
            .min(-1. - levels.peak);
        let gain = 10f64.powf(db / 20.);
        for v in &mut pcm {
            *v = (f64::from(*v) * gain).round() as i16;
        }
        let levels = audio::measure(&pcm);
        let simulated = simulate(&pcm, self.gaps);
        ensure!(simulated == pcm && levels.peak <= -0.8 && levels.peak > -45.);
        let after = self.dir.join("after.wav");
        let preview = self.dir.join("afterGame.wav");
        audio::write(&after, &pcm)?;
        audio::write(&preview, &simulated)?;
        let hash = blake3::hash(&fs::read(&after)?).to_string();
        row["hash"] = json!(hash);
        row["speed"] = json!(speed);
        row["afterLossMs"] = json!(0);
        row["afterPauseScore"] = json!(100);
        let result = transcript(self.root, &after)?;
        // For zero loss the two files are bit-identical. The digest cache
        // guarantees identical input and avoids a second inference.
        let game = transcript(self.root, &preview)?;
        row["after"] = json!(result.text);
        row["afterGame"] = json!(game.text);
        row["afterScore"] = json!(pct(delivery::word_match(self.target, &result.text)));
        row["afterGameScore"] = json!(pct(delivery::word_match(self.target, &game.text)));
        let comparable = verdict(&self.src.text, &self.first.text, &result.text)
            && asr::words(&result.text) == asr::words(&game.text)
            && row["gameScore"].as_f64().unwrap_or_default()
                <= pct(delivery::word_match(self.target, &game.text));
        let signal = active(&pcm) as f64 / active(self.pcm).max(1) as f64;
        let (status, reason) = if self.src.text.trim().is_empty() {
            ("review", "Сверь текст на слух, сценарий отсутствует")
        } else if !comparable {
            ("review", "Распознанные слова требуют сверки")
        } else if !(0.70..=1.2).contains(&signal) || (levels.rms - original.rms).abs() > 3. {
            ("review", "Изменилась длительность речи или громкость")
        } else {
            ("ready", "Речь вне пауз, текст проверен")
        };
        row["status"] = json!(status);
        row["reason"] = json!(reason);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn no_new_missing_words() {
        let text = "а вы не хотели бы поехать со мной на море";
        assert!(super::verdict(text, text, text));
        assert!(!super::verdict(
            text,
            text,
            "а вы хотели бы поехать со мной на море"
        ));
        assert!(!super::verdict("", text, text));
    }
}
