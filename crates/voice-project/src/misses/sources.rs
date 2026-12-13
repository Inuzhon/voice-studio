use super::*;
use std::{fs, io, time::SystemTime};

pub(super) fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false; // FILE_ATTRIBUTE_REPARSE_POINT, including junctions
        }
    }
    !meta.is_symlink()
}

fn directory(dir: &Path) -> Result<bool> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => Ok(meta.is_dir() && plain(&meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn role(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

// Config::load binds <bench>/voice-studio. Only accept the known launcher
// layouts, never a request path, a recursive search, a backup or an import.
pub(super) fn discover(
    live: &Path,
    empty: &mut HashMap<String, SystemTime>,
) -> Result<BTreeMap<String, PathBuf>> {
    let mut dirs = BTreeMap::new();
    if directory(live)? {
        dirs.insert("live".to_owned(), live.to_owned());
    }
    let Some(root) = live.parent().filter(|_| live.ends_with("live")) else {
        return Ok(dirs);
    };
    if let Some(bench) = root.parent().filter(|_| root.ends_with("voice-studio")) {
        for kind in ["pause", "retake"] {
            let trials = bench.join(format!("voice-{kind}-trials"));
            if !directory(&trials)? {
                continue;
            }
            for entry in fs::read_dir(trials)? {
                let entry = entry?;
                let Ok(key) = entry.file_name().into_string() else {
                    continue;
                };
                if key.len() == 16
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    && directory(&entry.path())?
                {
                    dirs.insert(format!("{kind}:{key}"), entry.path());
                }
            }
        }
    }
    let acting = root.join("acting");
    if directory(&acting)? {
        for entry in fs::read_dir(acting)? {
            let entry = entry?;
            let Ok(key) = entry.file_name().into_string() else {
                continue;
            };
            // Directory enumeration on Windows already includes the metadata.
            // Avoid two failed opens per acting project on every journal poll.
            let meta = entry.metadata()?;
            if !role(&key) || !meta.is_dir() || !plain(&meta) {
                continue;
            }
            let changed = meta.modified()?;
            if empty.get(&key) == Some(&changed) {
                continue;
            }
            let before = dirs.len();
            for kind in ["stream", "pack"] {
                let dir = entry.path().join(kind);
                if directory(&dir)? {
                    dirs.insert(format!("{kind}:{key}"), dir);
                }
            }
            // Some filesystems give a just-created project and its first
            // release the same timestamp. Don't negative-cache fresh folders.
            if before == dirs.len() && changed.elapsed().is_ok_and(|t| t.as_secs() >= 2) {
                empty.insert(key, changed);
            } else {
                empty.remove(&key);
            }
        }
    }
    Ok(dirs)
}
