//! Read-only miss history shared by Studio and the offline inventory tools.
//! Each build owns its cursor. Totals for all builds count a copied event once.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet, hash_map::Entry},
    path::{Path, PathBuf},
};
mod segments;
mod sources;

#[derive(Clone, Deserialize)]
pub struct Miss {
    pub id: String,
    pub pid: u32,
    pub session_ms: Option<u64>,
    pub seq: u64,
    pub at_ms: u64,
}

pub type Session = (u32, u64);

#[derive(Default, Copy, Clone)]
pub struct LineHits {
    pub last: u64,
    pub count: usize,
    first_index: usize,
}

#[derive(Default)]
pub struct Totals {
    pub rows: HashMap<String, LineHits>,
    last: u64,
    total: usize,
}

impl Totals {
    fn record(&mut self, hit: &Miss) -> &mut LineHits {
        self.total += 1;
        self.last = self.last.max(hit.at_ms);
        let entry = self.rows.entry(hit.id.clone()).or_default();
        entry.last = entry.last.max(hit.at_ms);
        entry.count += 1;
        entry
    }

    pub fn visible<'a>(
        &'a self,
        hidden: &'a HashSet<String>,
    ) -> impl Iterator<Item = (&'a String, &'a LineHits)> {
        self.rows.iter().filter(|(id, _)| !hidden.contains(*id))
    }

    pub fn session_stats(&self, hidden: &HashSet<String>) -> (usize, u64) {
        if hidden.is_empty() {
            return (self.total, self.last);
        }
        self.visible(hidden).fold((0, 0), |(n, last), (_, hits)| {
            (n + hits.count, last.max(hits.last))
        })
    }
}

#[derive(Default)]
pub struct Counts {
    pub all: Totals,
    pub sessions: HashMap<Session, Totals>,
}

impl Counts {
    fn record(&mut self, session: Session, hit: &Miss) -> &mut LineHits {
        self.sessions.entry(session).or_default().record(hit);
        self.all.record(hit)
    }

    pub fn view(&self, session: Option<Session>) -> Option<&Totals> {
        match session {
            Some(key) => self.sessions.get(&key),
            None => Some(&self.all),
        }
    }
}

#[derive(Default)]
pub struct Build {
    pub dir: PathBuf,
    pub counts: Counts,
    pub failed: bool,
    reader: segments::Reader,
    index: usize,
}

impl Build {
    pub fn skipped(&self) -> usize {
        self.reader.skipped + usize::from(self.reader.partial)
    }
}

// Use the decoded fields, independent of JSON formatting or file names.
// The ID shares the 16-byte block with the PID and needs no heap allocation.
#[derive(Hash, PartialEq, Eq, Clone, Copy)]
struct EventKey {
    session_ms: u64,
    seq: u64,
    at_ms: u64,
    line_and_pid: u128,
}

#[derive(Default)]
pub struct Journal {
    pub builds: BTreeMap<String, Build>,
    pub merged: Counts,
    pub firsts: Vec<Miss>,
    pub epoch: u64,
    pub revision: u64,
    empty_projects: HashMap<String, std::time::SystemTime>,
    // One entry per actual game event. Only copied logs need extra storage.
    events: HashMap<EventKey, usize>,
    copies: HashSet<(EventKey, usize)>,
}

impl Journal {
    pub fn refresh(&mut self, live: &Path) -> Result<()> {
        let dirs = sources::discover(live, &mut self.empty_projects)?;
        // A removed source or destructively rewritten history invalidates
        // the union. Normal appends and engine rotations never take this path.
        if self.builds.keys().any(|id| !dirs.contains_key(id)) || !self.update(&dirs) {
            *self = Self {
                epoch: self.epoch.wrapping_add(1),
                revision: self.revision.wrapping_add(1),
                ..Self::default()
            };
            ensure!(self.update(&dirs), "История изменилась во время чтения");
        }
        Ok(())
    }

    fn update(&mut self, dirs: &BTreeMap<String, PathBuf>) -> bool {
        for (name, dir) in dirs {
            let index = self.builds.len();
            let build = self.builds.entry(name.clone()).or_insert_with(|| Build {
                index,
                dir: dir.clone(),
                ..Build::default()
            });
            let before = (build.failed, build.reader.revision);
            let read = build.reader.refresh(dir, |hit, id| {
                let session = (hit.pid, hit.session_ms.unwrap_or_default());
                let key = EventKey {
                    session_ms: session.1,
                    seq: hit.seq,
                    at_ms: hit.at_ms,
                    line_and_pid: (u128::from(hit.pid) << 96) | id,
                };
                match self.events.entry(key) {
                    Entry::Vacant(slot) => {
                        slot.insert(build.index);
                        let row = self.merged.record(session, &hit);
                        build.counts.record(session, &hit);
                        // Sources may arrive out of chronological order. Keep
                        // discovery's append-only cursor stable in either case.
                        if row.count == 1 {
                            row.first_index = self.firsts.len();
                            self.firsts.push(hit);
                        } else if self.firsts[row.first_index].at_ms > hit.at_ms {
                            self.firsts[row.first_index] = hit;
                        }
                    }
                    Entry::Occupied(slot) => {
                        if *slot.get() != build.index && self.copies.insert((key, build.index)) {
                            build.counts.record(session, &hit);
                        }
                    }
                }
            });
            if matches!(read, Ok(segments::Change::Replaced)) {
                return false;
            }
            build.failed = read.is_err();
            if before != (build.failed, build.reader.revision) {
                self.revision = self.revision.wrapping_add(1);
            }
        }
        true
    }
}

/// One-off inventory tools cannot show partial results with a warning like
/// Studio can. A writer may still be completing the last line of each tail.
pub fn snapshot(live: &Path) -> Result<HashMap<String, LineHits>> {
    let mut journal = Journal::default();
    journal.refresh(live)?;
    for (name, build) in &journal.builds {
        ensure!(
            !build.failed && build.reader.skipped == 0,
            "Проверьте журнал пропусков в сборке {name}"
        );
    }
    Ok(journal.merged.all.rows)
}
