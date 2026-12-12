use voice_analysis::delivery::word_match;

fn unit(x: f64) -> f64 {
    if x.is_finite() { x.clamp(0., 1.) } else { 0. }
}

/// Editorial points, not probability. Missing measurements award no points.
/// The UI labels unverified words separately. See docs/delivery.md.
pub fn rank(t: &crate::catalog::Take) -> f64 {
    let words = t.transcript.as_ref().map_or(0., |r| {
        if r.exact && !t.draft.text.trim().is_empty() {
            40.
        } else {
            25. * word_match(&t.draft.text, &r.text)
        }
    });
    let voice = if let Some(p) = &t.profile {
        unit(p.percent / 100.)
    } else if let Some(s) = &t.similarity {
        let weight = 0.5 + 0.5 * unit(s.active_ms as f64 / 2000.);
        unit(s.cosine) * weight
    } else {
        0.
    };
    let tempo = unit(1. - t.ratio.log2().abs());
    let delivery = t.delivery.as_ref().map_or(0., |d| {
        13. * unit(d.timing)
            + 7. * unit(d.contour.unwrap_or(0.))
            + 5. * unit(d.dynamics.unwrap_or(0.))
    });
    let score = words + 25. * voice + 10. * tempo + delivery;
    (score.clamp(0., 100.) * 10.).round() / 10.
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn word_edits_cost_points_and_missing_evidence_never_wins() {
        assert_eq!(word_match("Я всё вижу", "я все вижу!"), 1.);
        assert_eq!(word_match("я вижу тебя здесь", "я вижу здесь"), 0.75);
        assert_eq!(
            word_match("я вижу тебя здесь", "я не вижу тебя здесь"),
            0.75
        );
        assert_eq!(word_match("я вижу тебя здесь", "я вижу тебя там"), 0.75);
        let mut t: crate::catalog::Take = serde_json::from_value(serde_json::json!({
            "id":"a", "source":"WAV", "draft":{"text":"я вижу тебя здесь"},
            "metrics":{"samples":48000,"peak":-1.0,"rms":-22.0,"lead_ms":0,"tail_ms":0},
            "created":1,"raw_ms":1000,"ratio":1.0,"gain":0.0,"offset":0
        }))
        .unwrap();
        assert_eq!(rank(&t), 10.);
        let temp = tempfile::tempdir().unwrap();
        let wav = temp.path().join("reference.wav");
        let tone: Vec<_> = (0..48_000)
            .map(|i| (16_000. * (std::f64::consts::TAU * 180. * i as f64 / 48_000.).sin()) as i16)
            .collect();
        voice_core::audio::write(&wav, &tone).unwrap();
        t.delivery = Some(voice_analysis::delivery::compare(&wav, &wav).unwrap());
        t.similarity = Some(voice_analysis::similarity::Score {
            cosine: 1.,
            second: None,
            active_ms: 2400,
            version: "test".into(),
        });
        assert_eq!(rank(&t), 60.);
        t.transcript = Some(
            serde_json::from_value(serde_json::json!({
                "exact":false,"model":"test","text":"я вижу тебя там","words":[]
            }))
            .unwrap(),
        );
        assert_eq!(rank(&t), 78.8);
        t.transcript.as_mut().unwrap().exact = true;
        assert_eq!(rank(&t), 100.);
        t.ratio = 0.5;
        assert_eq!(rank(&t), 90.);
    }
}
