//! A build has its own immutable table. Open it only when that build's
//! history is selected. Never use a request string as a local path.
use super::*;
use voice_project::misses::Build;

#[derive(Default)]
pub(super) struct Releases {
    cache: BTreeMap<String, Release>,
}

struct Release {
    manifest: Stamp,
    index: Option<(PathBuf, Stamp)>,
    active: HashSet<String>,
}

fn local(path: &Path, directory: bool) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(meta.file_attributes() & 0x400 == 0);
    }
    ensure!(
        !meta.is_symlink()
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            }
    );
    Ok(())
}

impl Releases {
    pub fn read(&mut self, key: &str, build: &Build) -> Result<Option<&HashSet<String>>> {
        let dir = &build.dir;
        let path = dir.join("current.json");
        let Some(manifest) = stamp(&path)? else {
            self.cache.remove(key);
            return Ok(None);
        };
        local(&path, false)?;
        if self.cache.get(key).is_none_or(|r| {
            r.manifest != manifest
                || r.index
                    .as_ref()
                    .is_some_and(|(path, s)| stamp(path).ok().flatten() != Some(*s))
        }) {
            let marker = if manifest.len <= 1024 {
                serde_json::from_slice::<Value>(&bounded(&path, 1024)?)?
            } else {
                Value::Null
            };
            let (active, index) = if marker["version"] == 2 {
                let key = marker["index"]
                    .as_str()
                    .filter(|k| hex(k, 64))
                    .context("Индекс сборки")?;
                let indices = dir.join("indices");
                local(&indices, true)?;
                let path = indices.join(format!("{key}.bin"));
                local(&path, false)?;
                let s = stamp(&path)?.context("Индекс сборки")?;
                let ids = stream::published(&path, blake3::Hash::from_hex(key)?)?;
                (ids, Some((path, s)))
            } else {
                (
                    Table::load(dir)?
                        .0
                        .entries
                        .into_iter()
                        .filter(|r| r.take.is_some())
                        .map(|r| r.id)
                        .collect(),
                    None,
                )
            };
            ensure!(stamp(&path)? == Some(manifest));
            if self.cache.len() >= 4 {
                self.cache.clear();
            }
            self.cache.insert(
                key.to_owned(),
                Release {
                    manifest,
                    index,
                    active,
                },
            );
        }
        Ok(Some(&self.cache[key].active))
    }
}
