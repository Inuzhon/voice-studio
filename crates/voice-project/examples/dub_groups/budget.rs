use super::*;
#[derive(Default, Serialize)]
pub(super) struct Calibration {
    pub lines: usize,
    pub localized: usize,
    pub seconds: f64,
    pub chars: u64,
    pub chars_per_second: f64,
}
#[derive(Default, Serialize)]
pub(super) struct Budget {
    pub receipts: usize,
    pub chars: u64,
    pub costs: u64,
    pub rate: f64,
    pub tag: f64,
    pub samples: [Calibration; NAMES.len()],
}
pub(super) fn clean(s: &str) -> String {
    use std::sync::LazyLock;
    static MARK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new("~[^~]*~").unwrap());
    MARK.replace_all(s, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
pub(super) fn length(s: &str) -> usize {
    if compare::ru(s) {
        clean(s).chars().count()
    } else {
        0
    }
}
impl Budget {
    fn receipts(&mut self, root: &Path) -> Result<()> {
        let parent = root.join("acting");
        if !parent.is_dir() {
            return Ok(());
        }
        let mut tags = 0;
        for dir in fs::read_dir(parent)? {
            let d = dir?;
            if !d.file_type()?.is_dir() {
                continue;
            }
            let takes = d.path().join("takes");
            if !takes.is_dir() || takes.is_symlink() {
                continue;
            }
            for f in fs::read_dir(takes)? {
                let f = f?;
                if !f.file_type()?.is_file() || f.path().extension().is_none_or(|e| e != "json") {
                    continue;
                }
                let meta = json_file(&f.path())?;
                if field(&meta, "model") != "eleven_v4" {
                    continue;
                }
                let Some(cost) = meta["cost"].as_u64() else {
                    continue;
                };
                let job = &meta["job"];
                let text = field(job, "text");
                let tag = field(job, "tag");
                if text.is_empty() {
                    continue;
                }
                let n = if tag.is_empty() {
                    0
                } else {
                    tag.chars().count() + 3
                };
                tags += n;
                self.receipts += 1;
                self.costs += cost;
                self.chars += (text.chars().count() + n) as u64;
            }
        }
        if self.receipts > 0 {
            self.rate = self.costs as f64 / self.chars as f64;
            self.tag = tags as f64 / self.receipts as f64;
        }
        Ok(())
    }
    pub fn predicted(&self, r: &Recording) -> f64 {
        let s = &self.samples[r.group];
        let rate = if s.localized >= 30 {
            s.chars_per_second
        } else {
            self.samples[0].chars_per_second
        };
        // This scenario assumes the unknown recording really contains speech.
        (f64::from(r.samples) / f64::from(CLOCK[r.group]) * rate).max(1.)
    }
}
pub(super) fn calibrate(root: &Path, inv: &Inventory) -> Result<Budget> {
    let mut budget = Budget::default();
    budget.receipts(root)?;
    ensure!(
        budget.rate > 0. && budget.rate.is_finite(),
        "Для оценки нужны квитанции Eleven v4 в acting"
    );
    for r in &inv.audio {
        let cohort = &mut budget.samples[r.group];
        cohort.lines += 1;
        if !r.signal || inv.hidden.contains(&r.id) {
            continue;
        }
        let Some(t) = inv.text.get(&r.id) else {
            continue;
        };
        let n = length(&t.ru);
        if n > 0 {
            cohort.localized += 1;
            cohort.chars += n as u64;
            cohort.seconds += f64::from(r.samples) / f64::from(CLOCK[r.group]);
        }
    }
    for s in &mut budget.samples {
        s.chars_per_second = s.chars as f64 / s.seconds.max(0.001);
    }
    ensure!(budget.samples[0].chars_per_second > 0.);
    Ok(budget)
}
