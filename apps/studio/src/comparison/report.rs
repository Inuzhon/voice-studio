use super::*;
use serde_json::json;
fn eligible(r: &Row) -> bool {
    r.fit_ok
        && r.errors == 0
        && r.margin > 0.
        && r.fit
            .as_ref()
            .is_some_and(|f| (0.8..=1.25).contains(&f.ratio))
}
fn shortlist(rows: &[Row]) -> (BTreeMap<&str, &str>, String) {
    let mut groups = BTreeMap::<&str, BTreeMap<&str, &Row>>::new();
    for r in rows {
        groups.entry(&r.id).or_default().insert(&r.mode, r);
    }
    let mut selected = BTreeMap::new();
    let mut tsv = String::from("actor\tid\tmode\tprofile\taligned_pair\ttempo\tfile\n");
    for (id, group) in groups {
        let Some(original) = group.get("original") else {
            continue;
        };
        if !MODES.iter().all(|m| group.contains_key(m)) {
            continue;
        }
        let actor = &original.actor;
        let best = ALL
            .iter()
            .filter_map(|m| group.get(m).copied())
            .filter(|r| eligible(r))
            .max_by(|a, b| a.profile.total_cmp(&b.profile));
        if let Some((r, f)) = best.and_then(|r| r.fit.as_ref().map(|f| (r, f))) {
            let mode = r.mode.as_str();
            selected.insert(id, mode);
            tsv += &format!(
                "{actor}\t{id}\t{mode}\t{:.5}\t{:.5}\t{:.5}\tmetrics/{mode}/{id}/ready.wav\n",
                r.profile, f.pair, f.ratio
            );
        } else {
            tsv += &format!("{actor}\t{id}\treview\t\t\t\t\n");
        }
    }
    (selected, tsv)
}
fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some((v[v.len() / 2] + v[(v.len() - 1) / 2]) / 2.)
}
// Selection policies are compared on the same ids, excluding lines without an eligible take.
fn selection_stats(rows: &[Row], picks: &BTreeMap<&str, &str>) -> Result<serde_json::Value> {
    let mut actors: BTreeSet<_> = rows.iter().map(|r| r.actor.as_str()).collect();
    actors.insert("*");
    let mut results = BTreeMap::new();
    for actor in actors {
        let selected: Vec<_> = rows
            .iter()
            .filter(|r| {
                (actor == "*" || r.actor == actor)
                    && picks.get(r.id.as_str()).copied() == Some(r.mode.as_str())
            })
            .collect();
        let mut policies = BTreeMap::new();
        for mode in std::iter::once("best").chain(
            ALL.into_iter()
                .filter(|m| rows.iter().any(|r| r.mode == *m)),
        ) {
            let first: BTreeMap<_, _> = rows
                .iter()
                .filter(|r| r.mode == mode && eligible(r))
                .map(|r| (&r.id, r))
                .collect();
            let chosen: Vec<_> = selected
                .iter()
                .map(|&r| first.get(&r.id).copied().unwrap_or(r))
                .collect();
            let mut s = summary(&chosen)?;
            s["preferred_count"] = json!(chosen.iter().filter(|r| r.mode == mode).count());
            policies.insert(mode, s);
        }
        results.insert(actor, policies);
    }
    Ok(json!(results))
}
pub(super) fn summary(rows: &[&Row]) -> Result<serde_json::Value> {
    let mut pairs = vec![];
    let mut correct_pairs = vec![];
    for (i, a) in rows.iter().enumerate() {
        for b in &rows[..i] {
            if a.actor == b.actor && !a.vector.is_empty() && !b.vector.is_empty() {
                let c = similarity::cosine(&a.vector, &b.vector)?;
                pairs.push(c);
                if a.errors == 0 && b.errors == 0 {
                    correct_pairs.push(c);
                }
            }
        }
    }
    let errors = rows.iter().map(|r| r.errors).sum::<usize>();
    let words = rows.iter().map(|r| r.words).sum::<usize>();
    let correct: Vec<_> = rows.iter().filter(|r| r.errors == 0).copied().collect();
    let valid: Vec<_> = rows.iter().filter(|r| !r.vector.is_empty()).collect();
    let mut profile: Vec<_> = valid.iter().map(|r| r.profile).collect();
    profile.sort_by(f64::total_cmp);
    Ok(json!({
        "n":rows.len(),"ok":correct.len(),"wer":errors as f64/words.max(1) as f64,
        "pair":median(valid.iter().map(|r|r.pair).collect()),"valid":valid.len(),
        "mect":median(rows.iter().filter_map(|r|r.other).collect()),
        "profile":median(profile.clone()),"low":profile.get(profile.len()/10),
        "correct_profile":median(correct.iter().map(|r|r.profile).collect()),
        "own":rows.iter().filter(|r|r.margin>0.).count(),
        "stable":median(pairs),"stable_ok":median(correct_pairs),
        "fit":rows.iter().filter(|r|r.fit.is_some()).count(),
        "aligned_ok":rows.iter().filter(|r|r.fit_ok).count(),
        "aligned_pair":median(rows.iter().filter_map(|r|r.fit.as_ref().map(|f|f.pair)).collect()),
        "timing":median(rows.iter().filter_map(|r|r.fit.as_ref().map(|f|f.timing)).collect()),
        "usable":rows.iter().filter(|r|eligible(r)).count()
    }))
}
pub(super) fn publish(dir: &Path, rows: &[Row], modes: &[&str], extra: Option<&str>) -> Result<()> {
    let mut stats = BTreeMap::new();
    let mut actors: BTreeSet<_> = rows.iter().map(|r| r.actor.as_str()).collect();
    actors.insert("*");
    let mut csv = String::from(
        "\u{feff}actor;id;mode;text;heard;errors;words;ms;active_ms;pair;mect;profile;rival;margin;fit;aligned_exact;aligned_heard;aligned_pair;timing;contour;dynamics;reason\n",
    );
    let quote = |v: &str| {
        format!(
            "\"{}{}\"",
            if v.starts_with(['=', '+', '-', '@']) {
                "'"
            } else {
                ""
            },
            v.replace('"', "\"\"")
        )
    };
    for r in rows {
        let f = r.fit.as_ref();
        let fmt = |f: Option<f64>| f.map(|n| format!("{n:.5}")).unwrap_or_default();
        let fields = [
            quote(&r.actor),
            quote(&r.id),
            quote(&r.mode),
            quote(&r.text),
            quote(&r.heard),
            r.errors.to_string(),
            r.words.to_string(),
            r.ms.to_string(),
            r.active.to_string(),
            fmt(Some(r.pair)),
            fmt(r.other),
            fmt(Some(r.profile)),
            quote(&r.rival),
            fmt(Some(r.margin)),
            fmt(f.map(|x| x.ratio)),
            r.fit_ok.to_string(),
            quote(f.map_or("", |x| x.heard.as_str())),
            fmt(f.map(|x| x.pair)),
            fmt(f.map(|x| x.timing)),
            fmt(f.and_then(|x| x.contour)),
            fmt(f.and_then(|x| x.dynamics)),
            quote(r.reason.as_deref().unwrap_or("")),
        ];
        if r.mode != "original" {
            csv += &fields.join(";");
            csv.push('\n');
        }
    }
    for actor in actors {
        let mut methods = BTreeMap::new();
        for mode in ["original"].into_iter().chain(modes.iter().copied()) {
            let included: Vec<_> = rows
                .iter()
                .filter(|r| r.mode == mode && (actor == "*" || actor == r.actor))
                .collect();
            methods.insert(mode, summary(&included)?);
        }
        stats.insert(actor, methods);
    }
    let pairs = paired(rows, modes);
    let mut object = json!({"stats":stats,"rows":rows,"pairs":pairs});
    if let Some(name) = extra {
        if name == "qwen" {
            let (picks, tsv) = shortlist(rows);
            object["picks"] = json!(picks);
            object["selection"] = selection_stats(rows, &picks)?;
            atomic(&dir.join("qwen-shortlist.tsv"), tsv.as_bytes())?;
        }
        atomic(&dir.join(format!("{name}.csv")), csv.as_bytes())?;
        atomic(
            &dir.join(format!("{name}.json")),
            &serde_json::to_vec_pretty(&object)?,
        )?;
        return Ok(());
    }
    let (picks, tsv) = shortlist(rows);
    object["picks"] = json!(picks);
    let selection = selection_stats(rows, &picks)?;
    atomic(
        &dir.join("selection.json"),
        &serde_json::to_vec_pretty(&selection)?,
    )?;
    object["selection"] = selection;
    atomic(&dir.join("shortlist.tsv"), tsv.as_bytes())?;
    atomic(&dir.join("pairs.json"), &serde_json::to_vec_pretty(&pairs)?)?;
    atomic(&dir.join("scores.csv"), csv.as_bytes())?;
    atomic(&dir.join("stats.json"), &serde_json::to_vec_pretty(&stats)?)?;
    atomic(&dir.join("scores.json"), &serde_json::to_vec(&object)?)?;
    let html = include_str!("compare.html").replace(
        "/*DATA*/",
        &serde_json::to_string(&object)?.replace('<', "\\u003c"),
    );
    atomic(&dir.join("compare.html"), html.as_bytes())?;
    Ok(())
}
// Per-utterance pairs stay intact. Means of different successes are not comparable.
fn paired(rows: &[Row], modes: &[&str]) -> serde_json::Value {
    let mut result = BTreeMap::new();
    let mut actors: BTreeSet<_> = rows.iter().map(|r| r.actor.as_str()).collect();
    actors.insert("*");
    let lookup: BTreeMap<_, _> = rows
        .iter()
        .map(|r| ((r.mode.as_str(), r.id.as_str()), r))
        .collect();
    for actor in actors {
        let mut data = BTreeMap::new();
        for (i, &a) in modes.iter().enumerate() {
            for &b in &modes[i + 1..] {
                let pairs: Vec<_> = rows
                    .iter()
                    .filter(|r| r.mode == a && (actor == "*" || r.actor == actor))
                    .filter_map(|l| lookup.get(&(b, l.id.as_str())).map(|&r| (l, r)))
                    .collect();
                let valid: Vec<_> = pairs
                    .iter()
                    .filter(|(l, r)| l.active > 0 && r.active > 0)
                    .collect();
                let both: Vec<_> = valid
                    .iter()
                    .filter(|(l, r)| l.errors == 0 && r.errors == 0)
                    .collect();
                let voices: Vec<_> = valid.iter().map(|(l, r)| r.profile - l.profile).collect();
                let strict: Vec<_> = both.iter().map(|(l, r)| r.profile - l.profile).collect();
                data.insert(format!("{a} -> {b}"), json!({
                "n":pairs.len(),"paired_voices":valid.len(),
                "gain_profile":median(voices.clone()),"wins_profile":voices.iter().filter(|&&d|d>0.).count(),
                "gain_pair":median(valid.iter().map(|(l,r)|r.pair-l.pair).collect()),
                "both_correct":both.len(),"gain_correct":median(strict.clone()),
                "wins_correct":strict.iter().filter(|&&d|d>0.).count(),
                "only_first":pairs.iter().filter(|(l,r)|l.errors==0&&r.errors>0).count(),
                "only_second":pairs.iter().filter(|(l,r)|l.errors>0&&r.errors==0).count(),
                "neither":pairs.iter().filter(|(l,r)|l.errors>0&&r.errors>0).count()
            }));
            }
        }
        result.insert(actor, data);
    }
    json!(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_median() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![1., 0.]), Some(0.5));
        assert_eq!(median(vec![0.4, 0.3, 0.1]), Some(0.3));
    }
    #[test]
    fn voice_magnitude_does_not_change_results() {
        let v = centroid(&[vec![1., 0.], vec![0., 100.]]).unwrap();
        assert!((v[0] - v[1]).abs() < 1e-5);
        assert!(centroid(&[vec![1., 0.]]).is_err());
    }
    #[test]
    fn picks_only_complete_groups_and_preserves_review() {
        let line = Line {
            actor: "A".into(),
            id: "abc".into(),
            text: "гоним".into(),
            path: PathBuf::new(),
        };
        let voices = Groups::from([("A".into(), vec![1., 0.]), ("B".into(), vec![0., 1.])]);
        let m = Measurement {
            key: String::new(),
            ms: 1500,
            active: 1200,
            vector: vec![1., 0.],
            heard: line.text.clone(),
            pair: 0.6,
            other: None,
            reason: None,
            fit: Some(Fit {
                heard: line.text.clone(),
                pair: 0.5,
                ratio: 1.,
                timing: 1.,
                contour: None,
                dynamics: None,
                hz: None,
                orig_hz: None,
            }),
        };
        let mut rows: Vec<_> = ["original"]
            .into_iter()
            .chain(MODES)
            .map(|mode| row(&line, mode, m.clone(), &voices).unwrap())
            .collect();
        assert!(shortlist(&rows[..4]).0.is_empty());
        rows[1].errors = 1;
        rows[2].fit_ok = false;
        rows[3].fit.as_mut().unwrap().ratio = 1.26;
        rows[4].profile = 0.6;
        assert_eq!(shortlist(&rows).0["abc"], MODES[3]);
        let result = selection_stats(&rows, &shortlist(&rows).0).unwrap();
        assert_eq!(result["*"]["best"]["n"], 1);
        assert_eq!(result["A"][MODES[0]]["preferred_count"], 0);
        assert_eq!(result["A"][MODES[3]]["preferred_count"], 1);
        rows[4].margin = -0.1;
        let (picks, tsv) = shortlist(&rows);
        assert!(picks.is_empty());
        assert!(tsv.contains("\treview\t"));
        rows.push(row(&line, "qwen/fixed", m.clone(), &voices).unwrap());
        assert_eq!(shortlist(&rows).0["abc"], "qwen/fixed");
        let result = selection_stats(&rows, &shortlist(&rows).0).unwrap();
        assert_eq!(result["*"]["qwen/fixed"]["preferred_count"], 1);
        assert_eq!(result["*"]["vox/fixed"]["preferred_count"], 0);
        assert_eq!(result["*"]["vox/fixed"]["n"], 1);
    }
}
