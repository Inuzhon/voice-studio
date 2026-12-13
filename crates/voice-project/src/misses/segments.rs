use super::{Miss, sources::plain};
use anyhow::{Result, ensure};
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::SystemTime,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

fn stamp(path: &Path, directory: bool) -> Result<Option<Stamp>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                plain(&meta)
                    && if directory {
                        meta.is_dir()
                    } else {
                        meta.is_file()
                    }
            );
            Ok(Some(Stamp {
                len: meta.len(),
                modified: meta.modified()?,
                created: meta.created().ok(),
            }))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[derive(Default)]
pub(super) struct Reader {
    segments: Vec<Stamp>,
    // The engine never edits archived files in place.
    prefix: Option<(Option<Stamp>, Option<Stamp>)>,
    offset: u64,
    // A copy in place can grow without changing the file's creation time.
    // Check a short suffix of the last committed line before resuming.
    suffix: Vec<u8>,
    pub skipped: usize,
    pub partial: bool,
    pub revision: u64,
}

pub(super) enum Change {
    Current,
    Replaced,
}

fn parse(line: &[u8]) -> Option<(Miss, u128)> {
    let hit = serde_json::from_slice::<Miss>(line).ok()?;
    if hit.id.len() != 24
        || !hit
            .id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || hit.at_ms > 8_640_000_000_000_000
    {
        return None;
    }
    let id = u128::from_str_radix(&hit.id, 16).ok()?;
    Some((hit, id))
}

impl Reader {
    pub fn refresh(&mut self, dir: &Path, mut record: impl FnMut(Miss, u128)) -> Result<Change> {
        let archive = dir.join("missing-archive");
        let previous = dir.join("missing.1.jsonl");
        let current = dir.join("missing.jsonl");
        let prefix = (stamp(&archive, true)?, stamp(&previous, false)?);
        let tail = stamp(&current, false)?;
        if self.prefix == Some(prefix)
            && let Some(s) = tail
            && let Some(&old) = self.segments.last()
        {
            if old == s {
                return Ok(Change::Current);
            }
            if s.created == old.created && s.len > old.len {
                return self.ingest(&current, s, true, &mut record);
            }
        }
        self.prefix = None;
        let mut files = Vec::new();
        if prefix.0.is_some() {
            for entry in fs::read_dir(archive)? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "jsonl") && entry.file_type()?.is_file() {
                    files.push(path);
                }
            }
            // Names are <pid>-<rotation time in ns>. The PID can be reused.
            files.sort_by_key(|path| {
                path.file_stem()?
                    .to_str()?
                    .rsplit('-')
                    .next()?
                    .parse::<u128>()
                    .ok()
            });
        }
        let mut segments = Vec::new();
        for path in files {
            if let Some(s) = stamp(&path, false)? {
                segments.push((path, s));
            }
        }
        if let Some(s) = prefix.1 {
            segments.push((previous, s));
        }
        if let Some(s) = tail {
            segments.push((current, s));
        }
        // A rename preserves the metadata. A normal rotation may include
        // previously unseen bytes at the end of the last known segment.
        let n = self.segments.len();
        if n > segments.len()
            || self.segments.iter().enumerate().any(|(i, old)| {
                let new = segments[i].1;
                *old != new && (i + 1 != n || old.len >= new.len || old.created != new.created)
            })
        {
            return Ok(Change::Replaced);
        }
        for (i, (path, s)) in segments.into_iter().enumerate().skip(n.saturating_sub(1)) {
            if self.segments.get(i) != Some(&s)
                && matches!(self.ingest(&path, s, i < n, &mut record)?, Change::Replaced)
            {
                return Ok(Change::Replaced);
            }
        }
        self.prefix = tail.map(|_| prefix);
        Ok(Change::Current)
    }

    fn ingest(
        &mut self,
        path: &Path,
        s: Stamp,
        append: bool,
        record: &mut impl FnMut(Miss, u128),
    ) -> Result<Change> {
        ensure!(s.len <= 2 << 20, "Файл журнала превышает лимит движка");
        let overlap = if append { self.suffix.len() } else { 0 };
        let start = if append {
            self.offset - overlap as u64
        } else {
            0
        };
        let mut file = fs::File::open(path)?;
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = vec![0; (s.len - start) as usize];
        file.read_exact(&mut bytes)?;
        if append {
            if !bytes.starts_with(&self.suffix) {
                return Ok(Change::Replaced);
            }
            self.segments.pop();
        } else {
            self.skipped += usize::from(self.partial);
        }
        self.segments.push(s);
        self.revision = self.revision.wrapping_add(1);
        self.offset = start + overlap as u64;
        self.partial = false;
        for line in bytes[overlap..].split_inclusive(|&b| b == b'\n') {
            let valid = if let Some((hit, id)) = parse(line) {
                record(hit, id);
                true
            } else {
                line.iter().all(u8::is_ascii_whitespace)
            };
            if line.ends_with(b"\n") {
                self.offset += line.len() as u64;
                self.skipped += usize::from(!valid);
            } else {
                // Re-read an unterminated tail on the next append.
                self.partial = !valid;
            }
        }
        let end = (self.offset - start) as usize;
        self.suffix.clear();
        self.suffix
            .extend_from_slice(&bytes[end.saturating_sub(128)..end]);
        Ok(Change::Current)
    }
}
