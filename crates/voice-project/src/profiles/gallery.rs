//! Compare single-speaker originals against named references, never dubbed takes.
//! An assignment is editorial metadata. Only explicit references affect a voice.
use super::*;
use crate::catalog::Project;
use std::{collections::HashMap, sync::Arc};

#[derive(Serialize, Deserialize, Clone)]
pub struct Print {
    hash: String,
    ms: usize,
    vector: Vec<f32>,
}

impl Print {
    pub fn cached(root: &Path, original: &Path) -> Result<Self> {
        let (vector, ms, hash) = similarity::cached_embedding(root, original)?;
        Ok(Self { hash, ms, vector })
    }
    pub fn read(root: &Path, original: &Path) -> Result<Self> {
        let (vector, ms, hash) = similarity::embedding(root, original)?;
        Ok(Self { hash, ms, vector })
    }
    fn valid(&self) -> bool {
        self.hash.len() == 64
            && self.hash.bytes().all(|c| c.is_ascii_hexdigit())
            && self.vector.len() == DIMENSIONS
            && similarity::cosine(&self.vector, &self.vector).is_ok()
    }
    fn normalized(&self) -> Result<Vec<f64>> {
        unit(self.vector.iter().copied().map(f64::from).collect())
    }
}

#[derive(Default, Serialize, Clone)]
pub struct Label {
    pub name: String,
    pub source: &'static str,
    pub reference: bool,
    pub percent: Option<f64>,
    pub margin: Option<f64>,
    pub active_ms: Option<usize>,
}
#[derive(Default, Serialize)]
pub struct Counts {
    pub assigned: usize,
    pub examples: usize,
    pub guessed: usize,
}
#[derive(Default)]
pub struct View {
    pub names: BTreeMap<String, Counts>,
    pub labels: HashMap<String, Label>,
}
impl View {
    pub fn matches(&self, id: &str, voice: &str, kind: &str) -> bool {
        let item = self.labels.get(id);
        (voice.is_empty() || item.is_some_and(|x| x.name == voice))
            && match kind {
                "reference" => item.is_some_and(|x| x.reference),
                "unknown" => item.is_none_or(|x| x.name.is_empty()),
                "unseen" => item.is_none(),
                "" => true,
                _ => item.is_some_and(|x| x.source == kind),
            }
    }
}

#[derive(Default)]
pub struct Gallery {
    // Sharding avoids rewriting the full collection on each page scan.
    prints: BTreeMap<String, Print>,
    profiles: Vec<Profile>,
    view: Option<Arc<View>>,
}
fn folder(root: &Path) -> PathBuf {
    root.join("voice-gallery").join(ENCODER)
}
impl Gallery {
    pub fn open(root: &Path) -> Self {
        let mut gallery = Self::default();
        gallery.reload_profiles(root);
        if let Ok(files) = fs::read_dir(folder(root)) {
            for file in files.flatten() {
                let path = file.path();
                if path.extension().is_none_or(|x| x != "json") {
                    continue;
                }
                if let Ok(data) = fs::read(path)
                    && let Ok(rows) = serde_json::from_slice::<BTreeMap<String, Print>>(&data)
                {
                    gallery.prints.extend(
                        rows.into_iter()
                            .filter(|(id, p)| valid_line(id) && p.valid()),
                    );
                }
            }
        }
        gallery
    }
    pub fn reload_profiles(&mut self, root: &Path) {
        match latest(root) {
            Ok(profiles) => self.profiles = profiles,
            Err(err) => eprintln!("Не удалось обновить голоса из профилей: {err}"),
        }
        self.invalidate();
    }
    pub fn invalidate(&mut self) {
        self.view = None;
    }
    pub fn duration(&self, id: &str) -> Option<usize> {
        self.prints.get(id).map(|p| p.ms)
    }
    pub fn save(&mut self, root: &Path, rows: Vec<(String, Print)>) -> Result<()> {
        let dir = folder(root);
        fs::create_dir_all(&dir)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("write.lock"))?;
        lock.try_lock()
            .context("Галерея обновляется в другом процессе")?;
        let mut groups = BTreeMap::new();
        for (id, p) in rows {
            ensure!(valid_line(&id) && p.valid(), "Некорректный слепок");
            groups
                .entry(id[..2].to_string())
                .or_insert_with(Vec::new)
                .push((id, p));
        }
        for (prefix, updates) in groups {
            let path = dir.join(format!("{prefix}.json"));
            let mut page: BTreeMap<String, Print> = if path.try_exists()? {
                serde_json::from_slice(&fs::read(&path)?)?
            } else {
                BTreeMap::new()
            };
            page.extend(updates);
            let tmp = tempfile::NamedTempFile::new_in(&dir)?;
            serde_json::to_writer(tmp.as_file(), &page)?;
            tmp.persist(path)?;
            self.prints.extend(
                page.into_iter()
                    .filter(|(id, p)| valid_line(id) && p.valid()),
            );
            self.invalidate();
        }
        Ok(())
    }
    pub fn view(&mut self, project: &Project) -> Arc<View> {
        if let Some(view) = &self.view {
            return view.clone();
        }
        let mut view = View::default();
        let mut samples: BTreeMap<String, Vec<Sample>> = BTreeMap::new();
        for (id, e) in project {
            let name = e.draft.actor.trim();
            if name.is_empty() {
                continue;
            }
            view.labels.insert(
                id.clone(),
                Label {
                    name: name.into(),
                    source: "assigned",
                    ..Default::default()
                },
            );
            if e.voice_reference
                && let Some(p) = self.prints.get(id)
                && p.ms >= 1000
                && let Ok(vector) = p.normalized()
            {
                samples.entry(name.into()).or_default().push(Sample {
                    label: String::new(),
                    source: Source::default(),
                    line: id.clone(),
                    hash: p.hash.clone(),
                    ms: p.ms,
                    vector,
                });
            }
        }
        // Old projects use “<role> · Диалоги” for a dialogue profile. Other
        // profile names are preserved, including multiple roles in one scene.
        for profile in &self.profiles {
            let name = profile.name.trim_end_matches(" · Диалоги").trim();
            if name.is_empty() {
                continue;
            }
            let set = samples.entry(name.into()).or_default();
            for s in &profile.samples {
                let id = &s.source.id;
                if !valid_line(id) || !s.source.take.is_empty() || s.ms < 1000 {
                    continue;
                }
                if let Some(assigned) = view.labels.get(id)
                    && assigned.name != name
                {
                    continue;
                }
                if !set.iter().any(|a| a.hash == s.hash || a.line == *id) {
                    let mut sample = s.clone();
                    sample.line = id.clone();
                    set.push(sample);
                }
            }
        }
        // Do not count duplicate audio twice, or teach two roles the same voice.
        let mut owners = HashMap::<String, HashSet<String>>::new();
        for (name, set) in &samples {
            for s in set {
                owners
                    .entry(s.hash.clone())
                    .or_default()
                    .insert(name.clone());
            }
        }
        let mut bank = Vec::new();
        for (name, mut set) in samples {
            view.names.entry(name.clone()).or_default();
            let mut seen = HashSet::new();
            set.retain(|s| owners[&s.hash].len() == 1 && seen.insert(s.hash.clone()));
            for s in &set {
                view.labels
                    .entry(s.line.clone())
                    .or_insert_with(|| Label {
                        name: name.clone(),
                        source: "profile",
                        ..Default::default()
                    })
                    .reference = true;
            }
            if let Ok(v) = center(&set, None) {
                bank.push((name, v, set.len()));
            }
        }
        for (id, p) in &self.prints {
            if let Some(label) = view.labels.get_mut(id) {
                label.active_ms = Some(p.ms);
                continue;
            }
            let mut label = Label {
                source: "uncertain",
                active_ms: Some(p.ms),
                ..Default::default()
            };
            if p.ms >= 1000
                && let Ok(v) = p.normalized()
            {
                let mut scores: Vec<_> = bank
                    .iter()
                    .map(|(name, c, n)| (cos(&v, c), name, *n))
                    .collect();
                scores.sort_by(|a, b| b.0.total_cmp(&a.0));
                if let Some(&(top, name, n)) = scores.first() {
                    let margin = scores.get(1).map(|s| top - s.0);
                    label.percent = Some(pct(top));
                    label.margin = margin.map(pct);
                    // Cosine is not a probability. Abstain on near ties and
                    // demand stronger evidence with just one reference/role.
                    let threshold = if n == 1 || margin.is_none() {
                        0.72
                    } else {
                        0.60
                    };
                    if top >= threshold && margin.is_none_or(|d| d >= 0.10) {
                        label.name = name.clone();
                        label.source = "guess";
                    }
                }
            }
            view.labels.insert(id.clone(), label);
        }
        for l in view.labels.values().filter(|l| !l.name.is_empty()) {
            let c = view.names.entry(l.name.clone()).or_default();
            c.assigned += usize::from(l.source == "assigned");
            c.examples += usize::from(l.reference);
            c.guessed += usize::from(l.source == "guess");
        }
        let view = Arc::new(view);
        self.view = Some(view.clone());
        view
    }
}
fn valid_line(id: &str) -> bool {
    id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(n: usize) -> String {
        format!("{n:024x}")
    }
    fn sample(n: usize, a: f32, b: f32, ms: usize) -> (String, Print) {
        let mut vector = vec![0.; DIMENSIONS];
        vector[0] = a;
        vector[1] = b;
        (
            id(n),
            Print {
                hash: format!("{n:064x}"),
                ms,
                vector,
            },
        )
    }

    #[test]
    fn recognition_respects_manual_assignments_and_abstains() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut gallery = Gallery::default();
        let mut concurrent = Gallery::default();
        gallery.save(
            root.path(),
            vec![sample(1, 1., 0., 1500), sample(2, 0., 1., 2000)],
        )?;
        concurrent.save(
            root.path(),
            vec![
                sample(3, 0.98, 0.02, 1100),
                sample(4, 1., 1., 1800),
                sample(5, 1., 0., 999),
            ],
        )?;
        let mut gallery = Gallery::open(root.path());
        let mut project = Project::default();
        for (i, name) in [(1, "А"), (2, "Б")] {
            let e = project.entry(id(i)).or_default();
            e.draft.actor = name.into();
            e.voice_reference = true;
        }
        let v = gallery.view(&project);
        assert!(v.matches(&id(1), "А", "reference"));
        assert!(v.matches(&id(3), "А", "guess"));
        assert!(v.matches(&id(4), "", "uncertain"));
        assert!(v.matches(&id(5), "", "unknown"));
        assert!(v.matches(&id(6), "", "unseen"));
        project.entry(id(3)).or_default().draft.actor = "Своя роль".into();
        gallery.invalidate();
        let v = gallery.view(&project);
        assert!(v.matches(&id(3), "Своя роль", "assigned"));
        assert_eq!(v.names["Своя роль"].examples, 0);
        let duplicate = gallery.prints[&id(1)].clone();
        gallery.save(root.path(), vec![(id(2), duplicate)])?;
        let v = gallery.view(&project);
        assert_eq!(v.names["А"].examples, 0);
        assert_eq!(v.names["Б"].examples, 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires local original voice profiles"]
    fn evaluate_held_out_originals() -> Result<()> {
        let root =
            std::env::var_os("VICTORY_TEST_STUDIO_DIR").context("VICTORY_TEST_STUDIO_DIR")?;
        let profiles = latest(Path::new(&root))?;
        let mut seen = HashSet::new();
        let (mut correct, mut wrong, mut uncertain) = (0, 0, 0);
        for p in &profiles {
            let name = p.name.trim_end_matches(" · Диалоги").trim();
            for s in &p.samples {
                let id = &s.source.id;
                if !valid_line(id)
                    || !s.source.take.is_empty()
                    || s.ms < 1000
                    || !seen.insert(s.hash.clone())
                {
                    continue;
                }
                let mut g = Gallery {
                    profiles: profiles.clone(),
                    ..Default::default()
                };
                for other in &mut g.profiles {
                    other
                        .samples
                        .retain(|a| a.hash != s.hash && a.source.id != *id);
                }
                g.prints.insert(
                    id.clone(),
                    Print {
                        hash: s.hash.clone(),
                        ms: s.ms,
                        vector: s.vector.iter().map(|x| *x as f32).collect(),
                    },
                );
                let view = g.view(&Project::default());
                let label = &view.labels[id];
                if label.name == name {
                    correct += 1
                } else if label.name.is_empty() {
                    uncertain += 1
                } else {
                    wrong += 1
                }
            }
        }
        eprintln!(
            "Profiles: {}, matches: {correct}, different: {wrong}, abstained: {uncertain}",
            profiles.len()
        );
        ensure!(correct + wrong + uncertain > 0, "Нет подходящих эталонов");
        Ok(())
    }
}
