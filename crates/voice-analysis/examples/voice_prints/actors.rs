//! Voice similarity is evidence, never a deduplication rule. Calibrate on
//! disjoint utterances, with hashes shared by two roles excluded altogether.
use super::*;
use catalog::{files, name};

type Groups<'a> = BTreeMap<String, Vec<&'a Print>>;
type Pair = (bool, f64);

struct Center {
    actor: String,
    sum: Vec<f32>,
    unit: Vec<f32>,
    hashes: HashSet<String>,
}

impl Center {
    fn new(actor: &str, refs: &[&Print]) -> Result<Self> {
        let mut sum = vec![0f32; DIMENSIONS];
        let mut hashes = HashSet::new();
        for r in refs {
            ensure!(hashes.insert(r.hash.clone()));
            for (a, b) in sum.iter_mut().zip(&r.vector) {
                *a += b;
            }
        }
        Ok(Self {
            actor: actor.into(),
            unit: unit(sum.clone())?,
            sum,
            hashes,
        })
    }
    fn score(&self, p: &Print) -> f64 {
        if self.hashes.contains(&p.hash) {
            // A reference must also agree with the rest of the profile.
            let other = self.sum.iter().zip(&p.vector).map(|(x, y)| x - y).collect();
            return unit(other).map_or(-1., |v| dot(&v, &p.vector));
        }
        dot(&self.unit, &p.vector)
    }
}

#[derive(Deserialize)]
struct Profile {
    family: String,
    name: String,
    encoder: String,
    revision: u64,
    samples: Vec<Sample>,
}
#[derive(Deserialize)]
struct Sample {
    hash: String,
    line: String,
    source: Source,
}
#[derive(Deserialize)]
struct Source {
    id: String,
    take: String,
    voice: String,
}

fn known<'a>(root: &Path, orig: &'a Index) -> Result<(Groups<'a>, BTreeMap<String, String>)> {
    let alias = root.join("lead-cast/aliases.json");
    let alias: HashMap<String, String> = if alias.exists() {
        read(&alias)?
    } else {
        HashMap::new()
    };
    let mut latest: BTreeMap<String, Profile> = BTreeMap::new();
    for path in files(&root.join("profiles"))? {
        if !name(&path)
            .strip_suffix(".json")
            .is_some_and(|id| valid(id, 32))
        {
            continue;
        }
        let p: Profile = read(&path)?;
        if p.encoder == ENCODER
            && valid(&p.family, 32)
            && latest
                .get(&p.family)
                .is_none_or(|old| old.revision < p.revision)
        {
            latest.insert(p.family.clone(), p);
        }
    }
    let mut groups = Groups::new();
    let mut names = BTreeMap::new();
    for (family, p) in latest {
        let target = alias.get(&family).unwrap_or(&family);
        ensure!(valid(target, 32));
        let actor = format!("profile:{target}");
        if target == &family {
            names.insert(actor.clone(), p.name);
        }
        for s in p.samples {
            if s.source.id == s.line
                && s.source.voice.is_empty()
                && s.source.take.is_empty()
                && let Some(v) = orig.get(&s.line)
                && v.hash == s.hash
            {
                groups.entry(actor.clone()).or_default().push(v);
            }
        }
    }
    for dir in files(&root.join("chase/jobs"))? {
        let c = dir.join("center.json");
        let sel = dir.join("selection.json");
        if !(c.is_file() && sel.is_file()) {
            continue;
        }
        let slug = name(&dir);
        ensure!(
            slug.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        );
        let actor = slug
            .strip_prefix("street-")
            .map_or_else(|| format!("chase:{slug}"), |key| format!("street:{key}"));
        let center: Value = read(&c)?;
        let selected: Value = read(&sel)?;
        let hash = blake3::hash(&fs::read(dir.join("sample.wav"))?).to_string();
        let rows = selected["rows"]
            .as_array()
            .context("Нет примеров профиля")?;
        ensure!(
            center["encoder"] == ENCODER
                && selected["hash"] == hash
                && center["hash"] == hash
                && selected["source"] == center["source"]
                && center["count"] == rows.len(),
            "Несовпадение профиля {slug}"
        );
        let mut refs = vec![];
        for row in rows {
            if let Some(v) = orig.get(row["id"].as_str().unwrap_or_default()) {
                refs.push(v);
            }
        }
        if refs.len() < 6 || refs.len() * 4 < rows.len() * 3 {
            continue;
        }
        let rebuilt = Center::new(&actor, &refs)?;
        let official = unit(serde_json::from_value(center["center"].clone())?)?;
        ensure!(
            dot(&rebuilt.unit, &official) > 0.96,
            "Не совпадают примеры {slug}"
        );
        names.insert(actor.clone(), slug.into());
        groups.insert(actor, refs);
    }
    let mut by_hash = HashMap::<&str, HashSet<&str>>::new();
    for (actor, refs) in &groups {
        for p in refs {
            by_hash.entry(&p.hash).or_default().insert(actor);
        }
    }
    let shared = by_hash
        .into_iter()
        .filter(|(_, actors)| actors.len() > 1)
        .map(|(h, _)| h.to_owned())
        .collect::<HashSet<_>>();
    for refs in groups.values_mut() {
        refs.retain(|p| !shared.contains(&p.hash));
        refs.sort_by_key(|p| &p.hash);
        refs.dedup_by_key(|p| &p.hash);
    }
    groups.retain(|_, r| r.len() >= 6);
    Ok((groups, names))
}

fn pairs(refs: &[(&str, &Print)], police: bool) -> Vec<Pair> {
    let mut scores = vec![];
    for (i, (a, x)) in refs.iter().enumerate() {
        for (b, y) in &refs[..i] {
            if police && !(a.starts_with("chase:") && b.starts_with("chase:")) {
                continue;
            }
            scores.push((a == b, dot(&x.vector, &y.vector)));
        }
    }
    scores
}

fn errors(pairs: &[Pair], cut: f64) -> Value {
    let (mut tp, mut tn, mut fp, mut missed) = (0, 0, 0, 0);
    for &(same, score) in pairs {
        match (same, score >= cut) {
            (true, true) => tp += 1,
            (true, false) => missed += 1,
            (false, true) => fp += 1,
            (false, false) => tn += 1,
        }
    }
    json!({"cut":cut,"tp":tp,"fp":fp,"fn":missed,"tn":tn})
}

fn cutoff(train: &[Pair]) -> f64 {
    // Choose before examining held-out labels. Allow abstention even if it
    // leaves most short or expressive utterances without an accepted pair.
    let max_other = train
        .iter()
        .filter(|x| !x.0)
        .map(|x| x.1)
        .fold(0., f64::max);
    if train.iter().filter(|x| !x.0).count() < 500 {
        return 1.01;
    }
    ((max_other + 0.02) * 100.).ceil().max(60.) / 100.
}

fn verdict(centers: &[Center], p: &Print) -> (String, f64) {
    let (mut role, mut best, mut next) = ("", -1., -1.);
    for c in centers {
        let score = c.score(p);
        if score > best {
            next = best;
            best = score;
            role = &c.actor;
        } else if score > next {
            next = score;
        }
    }
    let (min, gap) = if p.ms < 1400 {
        (0.73, 0.13)
    } else {
        (0.64, 0.10)
    };
    if centers.len() < 2 || best < min || best - next < gap {
        role = "";
    }
    (role.to_string(), best.max(0.))
}

fn evaluate(centers: &[Center], refs: &[(&str, &Print)]) -> Value {
    let (mut right, mut wrong, mut abstained) = (0, 0, 0);
    for (actor, p) in refs {
        let (chosen, _) = verdict(centers, p);
        if chosen.is_empty() {
            abstained += 1;
        } else if chosen == *actor {
            right += 1;
        } else {
            wrong += 1;
        }
    }
    json!({"right":right,"wrong":wrong,"abstained":abstained})
}

// Hard negatives: similar words can bias a speaker encoder. Group only within
// the same normalized full transcript and keep direct, independent recordings.
fn same_words(root: &Path, orig: &Index, centers: &[Center], cut: f64) -> Result<Value> {
    let mut groups = BTreeMap::<String, Vec<(&str, &Print)>>::new();
    let mut seen = HashSet::new();
    for c in centers {
        let Some(slug) = c.actor.strip_prefix("chase:") else {
            continue;
        };
        let path = root.join("chase/jobs").join(slug).join("text-0.tsv");
        if !path.is_file() {
            continue;
        }
        for line in BufReader::new(File::open(path)?).lines().skip(1) {
            let line = line?;
            let fields = line.splitn(4, '\t').collect::<Vec<_>>();
            if fields.len() != 4 {
                continue;
            }
            let Some(p) = orig.get(fields[0]) else {
                continue;
            };
            if !seen.insert(&p.hash) {
                continue;
            }
            let text = fields[3]
                .to_lowercase()
                .split_whitespace()
                .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !text.is_empty() {
                groups.entry(text).or_default().push((&c.actor, p));
            }
        }
    }
    let repeated = groups.values().filter(|v| v.len() > 1).collect::<Vec<_>>();
    let scores = repeated
        .iter()
        .flat_map(|group| pairs(group, false))
        .collect::<Vec<_>>();
    Ok(json!({"phrases":repeated.len(),"bySource":errors(&scores,cut)}))
}

// Report source banks separately from clean profile references. A dispatch
// bank suggests a role but is not independent proof of an actor's identity.
fn dispatch(
    root: &Path,
    orig: &Index,
    centers: &[Center],
    fitted: &[Center],
    test: &[(&str, &Print)],
    cut: f64,
) -> Result<Value> {
    let mut groups = Vec::new();
    let mut external = Vec::new();
    let mut pair_centers = Vec::new();
    let hashes = centers
        .iter()
        .flat_map(|c| &c.hashes)
        .collect::<HashSet<_>>();
    for c in centers {
        let Some(slug) = c.actor.strip_prefix("chase:") else {
            continue;
        };
        let dir = root.join("chase/jobs").join(slug);
        let metadata: Value = read(&dir.join("center.json"))?;
        let bank = metadata["source"].as_str().context("Нет банка")?;
        if !matches!(bank, "0xd22595cd38f2e2ed" | "0x8d69c701181f6777") {
            continue;
        }
        pair_centers.push(c);
        let mut rows = 0;
        let mut accepted = 0;
        let mut confused = BTreeMap::new();
        let mut seen = HashSet::new();
        for line in BufReader::new(File::open(dir.join("subset.tsv"))?)
            .lines()
            .skip(1)
        {
            let line = line?;
            let mut fields = line.split('\t');
            let id = fields.next().unwrap_or_default();
            if !fields
                .nth(1)
                .is_some_and(|s| s.split_once('/').is_some_and(|(v, _)| v == bank))
            {
                continue;
            }
            rows += 1;
            let Some(p) = orig.get(id) else { continue };
            if p.source != "police32" || hashes.contains(&p.hash) || !seen.insert(&p.hash) {
                continue;
            }
            external.push((c.actor.as_str(), p));
            let (prediction, _) = verdict(centers, p);
            if prediction == c.actor {
                accepted += 1;
            } else if !prediction.is_empty() {
                *confused.entry(prediction).or_insert(0usize) += 1;
            }
        }
        let held = test
            .iter()
            .copied()
            .filter(|(k, _)| *k == c.actor)
            .collect::<Vec<_>>();
        let wrong: usize = confused.values().sum();
        groups.push(json!({"actor":c.actor,"bank":bank,"samples":rows,
            "references":c.hashes.len(),"train":c.hashes.len()-held.len(),"held":held.len(),
            "referenceCheck":evaluate(fitted,&held),
            "otherSamples":{"usable":seen.len(),"agreed":accepted,"conflicts":confused,
               "abstained":seen.len()-accepted-wrong}}));
    }
    let held = test
        .iter()
        .copied()
        .filter(|(k, _)| pair_centers.iter().any(|c| c.actor == *k))
        .collect::<Vec<_>>();
    let similarity = match pair_centers.as_slice() {
        [a, b] => Some(dot(&a.unit, &b.unit)),
        _ => None,
    };
    Ok(
        json!({"roles":groups,"centerCosine":similarity,"heldPairs":errors(&pairs(&held,false),cut),
        "otherBankPairs":errors(&pairs(&external,false),cut)}),
    )
}

pub(super) struct Gallery {
    pub report: Value,
    centers: Vec<Center>,
}
impl Gallery {
    pub fn new(root: &Path, orig: &Index) -> Result<Self> {
        let (groups, names) = known(root, orig)?;
        let (mut train, mut test, mut fitted, mut centers) = (vec![], vec![], vec![], vec![]);
        for (actor, refs) in &groups {
            let mut selected = vec![];
            for (i, &p) in refs.iter().enumerate() {
                if i % 3 == 0 {
                    test.push((actor.as_str(), p));
                } else {
                    train.push((actor.as_str(), p));
                    selected.push(p);
                }
            }
            fitted.push(Center::new(actor, &selected)?);
            centers.push(Center::new(actor, refs)?);
        }
        let a = pairs(&train, false);
        let b = pairs(&test, false);
        let police = pairs(&test, true);
        let cut = cutoff(&a);
        let police_test = test
            .iter()
            .copied()
            .filter(|(k, _)| k.starts_with("chase:"))
            .collect::<Vec<_>>();
        let mut assigned = BTreeMap::<String, usize>::new();
        let mut by_source = BTreeMap::<&str, usize>::new();
        for p in orig.values() {
            let (actor, _) = verdict(&centers, p);
            *assigned
                .entry(if actor.is_empty() {
                    "unassigned".into()
                } else {
                    actor
                })
                .or_default() += 1;
            *by_source.entry(p.source).or_default() += 1;
        }
        let profiles = groups
            .iter()
            .map(|(key, refs)| json!({"key":key,"name":names.get(key),"references":refs.len()}))
            .collect::<Vec<_>>();
        let sweep = [0.35, 0.40, 0.45, 0.50, 0.55, 0.60, 0.65, 0.70, 0.75, 0.80]
            .map(|x| json!({"all":errors(&b,x),"police":errors(&police,x)}));
        let report = json!({"profiles":profiles,"assignments":assigned,"sources":by_source,
            "train":errors(&a,cut),"test":errors(&b,cut),"testPolice":errors(&police,cut),
            "identification":evaluate(&fitted,&test),"identificationPolice":evaluate(&fitted,&police_test),
            "dispatch":dispatch(root,orig,&centers,&fitted,&test,cut)?,
            "samePoliceTranscript":same_words(root,orig,&centers,cut)?,
            "sweep":sweep});
        Ok(Self { report, centers })
    }
    pub fn identify(&self, p: &Print) -> (String, f64) {
        verdict(&self.centers, p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(id: &str, x: f32, y: f32) -> Print {
        let mut v = vec![0.; DIMENSIONS];
        v[0] = x;
        v[1] = y;
        Print {
            hash: id.into(),
            vector: unit(v).unwrap(),
            ms: 1550,
            source: "clip",
        }
    }
    #[test]
    fn profile_cannot_vote_for_itself_or_a_close_tie() -> Result<()> {
        let x = sample("x", 1., 0.);
        let y = sample("y", 0., 1.);
        let mix = sample("mix", 1., 1.);
        let c = Center::new("one", &[&x, &y])?;
        assert!(c.score(&x) < 0.001);
        assert!(Center::new("dup", &[&x, &x]).is_err());
        let profiles = [Center::new("a", &[&x])?, Center::new("b", &[&y])?];
        assert!(verdict(&profiles, &mix).0.is_empty());
        assert_eq!(verdict(&profiles, &sample("new", 1., 0.1)).0, "a");
        Ok(())
    }
    #[test]
    fn calibration_needs_negatives_and_holds_a_safety_margin() {
        assert!(cutoff(&[(true, 1.)]) > 1.);
        let mut pairs = vec![(false, 0.2); 501];
        pairs.push((false, 0.67));
        pairs.push((true, 0.54));
        let cut = cutoff(&pairs);
        assert!(cut >= 0.69);
        assert_eq!(errors(&pairs, cut)["fp"], 0);
        assert_eq!(errors(&pairs, cut)["fn"], 1);
    }
}
