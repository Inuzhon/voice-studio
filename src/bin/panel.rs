//! Local ACRSR_HUB speech panel. No edits to game or studio projects.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use voice_studio::archive::{Clip, Tools, extract};
#[derive(Serialize, Deserialize, Clone)]
struct Item {
    actor: String,
    id: String,
    wave: String,
    label: String,
    text: String,
    wav: PathBuf,
    samples: u32,
    vector: Vec<f32>,
}
fn save(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    if path.exists() {
        ensure!(
            fs::read(path)? == data.as_ref(),
            "Already exists, different contents: {}",
            path.display()
        );
        return Ok(());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(data.as_ref())?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
fn extract_actor(root: &Path, tools: &Tools, index: &str, actor: &str) -> Result<()> {
    let d = root.join(actor);
    fs::create_dir_all(&d)?;
    ensure!(d.canonicalize()?.starts_with(root.canonicalize()?));
    let mut unique = HashSet::new();
    let mut items = Vec::new();
    let (place, who) = actor.split_once('_').context("Expected scene and role")?;
    for s in index
        .lines()
        .filter(|s| s.starts_with("single\tACRSR_HUB_"))
    {
        let f: Vec<_> = s.split('\t').collect();
        ensure!(f.len() == 14);
        if !f[1].starts_with(&format!("ACRSR_HUB_{place}AU_"))
            || f[4] != who
            || f[12] != "Opus-mono"
        {
            continue;
        }
        let samples: u32 = f[13].parse()?;
        let text = f[5].split_whitespace().collect::<Vec<_>>().join(" ");
        if !(78000..=288000).contains(&samples)
            || text.contains(|c: char| {
                !(" .,!?-–—…«»".contains(c) || ('А'..='я').contains(&c) || "Ёё".contains(c))
            })
            || text.chars().count() < 13
            || text.chars().count() > 90
            || !unique.insert(text.to_lowercase())
        {
            continue;
        }
        let id = blake3::hash(
            format!(
                "{}\n{}\n{}\n{}\n{}\n{}\n{}",
                f[1], f[2], f[3], f[7], f[10], f[13], f[0]
            )
            .as_bytes(),
        )
        .to_hex()[..24]
            .to_owned();
        let wav = d.join(&id).join(format!("{}.wav", f[2]));
        items.push((
            Item {
                actor: actor.into(),
                id,
                wave: f[1].into(),
                label: f[3].into(),
                text,
                wav,
                samples,
                vector: Vec::new(),
            },
            Clip {
                archive: f[7].into(),
                selector: f[10].into(),
                stream: f[2].into(),
                samples,
            },
        ));
    }
    items.sort_by_key(|i| i.0.samples.abs_diff(150000));
    items.truncate(36);
    println!("{actor}: {} candidates", items.len());
    let mut selected = vec![];
    for (item, clip) in items {
        if !item.wav.is_file() {
            let p = extract(tools, &clip, item.wav.parent().unwrap())?;
            ensure!(p == item.wav);
        }
        let w = hound::WavReader::open(&item.wav)?;
        ensure!(
            w.duration() == item.samples
                && w.spec().channels == 1
                && w.spec().sample_rate == 48000
                && w.spec().bits_per_sample == 16
        );
        selected.push(item);
    }
    save(&d.join("index.json"), serde_json::to_vec_pretty(&selected)?)?;
    println!("{actor}: extracted");
    Ok(())
}
fn main() -> Result<()> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let env = fs::read_to_string(base.join("victory-src/.env"))?;
    let setting = |k: &str| -> Result<PathBuf> {
        let path = env
            .lines()
            .find_map(|s| s.strip_prefix(k))
            .context("missing setting")?
            .trim()
            .trim_matches('"');
        Ok(base.join("victory-src").join(path))
    };
    let bench = setting("VICTORY_BENCH_CACHE_ROOT=")?;
    let tools=Tools{game:setting("VICTORY_GAME_DIR=")?,cli:base.join("tools/openrage-cli.exe"),victory:PathBuf::new()};
    let studio = bench.join("voice-studio");
    let root = studio.join("cast100/sources");
    ensure!(
        studio.canonicalize()?.starts_with(bench.canonicalize()?)
            && fs2::available_space(&studio)? > 1024 * 1024 * 1024
    );
    fs::create_dir_all(&root)?;
    ensure!(root.canonicalize()?.starts_with(studio.canonicalize()?));
    let mut args = std::env::args().skip(1);
    let mode = args.next().context("Specify operation")?;
    let actors: Vec<_> = args.collect();
    ensure!(
        !actors.is_empty()
            && actors
                .iter()
                .all(|x| x.len() == 5 && x.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
    );
    if mode == "extract" {
        let index = fs::read_to_string(bench.join("voice-studio/voices.tsv"))?;
        for actor in actors {
            extract_actor(&root, &tools, &index, &actor)?
        }
        return Ok(());
    }
    if mode == "embed" {
        return embedding(&root, &studio.join("gigaam"), &actors);
    }
    if mode == "export" {
        return export(&root, &actors);
    }
    anyhow::bail!("unknown operation")
}
fn centroid(rows: &[Item], except: &str) -> Result<Vec<f32>> {
    let mut c = vec![0.; 256];
    for row in rows.iter().filter(|x| x.id != except) {
        for (a, b) in c.iter_mut().zip(&row.vector) {
            *a += b;
        }
    }
    normalize(&mut c)?;
    Ok(c)
}
fn export(root: &Path, actors: &[String]) -> Result<()> {
    ensure!(actors.len() == 5);
    let mut groups = Vec::new();
    let mut unique = HashSet::new();
    for a in actors {
        let mut v: Vec<Item> =
            serde_json::from_slice(&fs::read(root.join(a).join("vectors.json"))?)?;
        let center = centroid(&v, "")?;
        let similarity = |i: &Item| dot(&i.vector, &center);
        v.sort_by(|x, y| similarity(y).total_cmp(&similarity(x)));
        let long = v
            .iter()
            .position(|i| (144000..=288000).contains(&i.samples))
            .context("No suitable reference")?;
        v.swap(0, long);
        v.retain(|i| {
            unique.insert(
                i.text
                    .to_lowercase()
                    .chars()
                    .filter(|x| x.is_alphabetic())
                    .collect::<String>(),
            )
        });
        ensure!(v.len() >= 25, "{a} only {} unique lines", v.len());
        v.truncate(25);
        groups.push(v);
    }
    let head = "actor\tid\ttext\twav\n";
    let mut tests = head.to_owned();
    let mut refs = head.to_owned();
    let mut files = vec![];
    let centers: Vec<_> = groups
        .iter()
        .map(|g| centroid(&g[..5], ""))
        .collect::<Result<_>>()?;
    let mut hashes = HashSet::new();
    for (i, g) in groups.iter().enumerate() {
        let mut min = 1f32;
        let mut gap = 2f32;
        let mut tsv = [head.to_owned(), head.to_owned()];
        let mut audit = String::from("wave\tid\tlabel\tseconds\town\tother\tgap\n");
        for (n, item) in g.iter().enumerate() {
            ensure!(hashes.insert(blake3::hash(&fs::read(&item.wav)?)));
            let own = dot(&item.vector, &centroid(&g[..5], &item.id)?);
            let other = centers
                .iter()
                .enumerate()
                .filter(|(k, _)| *k != i)
                .map(|(_, c)| dot(&item.vector, c))
                .fold(-1.0, f32::max);
            min = min.min(own);
            gap = gap.min(own - other);
            ensure!(own > other, "{}: {own} vs {other}", item.wave);
            let k = usize::from(n >= 5);
            let line = format!(
                "{}\t{}\t{}\t{}\n",
                item.actor,
                item.id,
                item.text,
                item.wav.display()
            );
            tsv[k].push_str(&line);
            if k == 0 {
                refs.push_str(&line)
            } else {
                tests.push_str(&line)
            }
            audit.push_str(&format!(
                "{}\t{}\t{}\t{:.3}\t{:.4}\t{:.4}\t{:.4}\n",
                item.wave,
                item.id,
                item.label,
                item.samples as f32 / 48000.,
                own,
                other,
                own - other
            ));
        }
        println!(
            "{} low {min:.3}, min margin {gap:.3}; {:.3} s {} {}",
            actors[i],
            g[0].samples as f32 / 48000.,
            g[0].wave,
            g[0].text
        );
        let d = root.join(&actors[i]);
        files.extend([
            (d.join("refs.tsv"), tsv[0].clone()),
            (d.join("test.tsv"), tsv[1].clone()),
            (d.join("audit.tsv"), audit),
        ]);
    }
    files.extend([
        (root.join("refs.tsv"), refs),
        (root.join("test.tsv"), tests),
    ]);
    for (p, s) in files {
        save(&p, s)?
    }
    Ok(())
}
fn embedding(root: &Path, env: &Path, actors: &[String]) -> Result<()> {
    let venv = env.join("runtime");
    let cfg = fs::read_to_string(venv.join("pyvenv.cfg"))?;
    let home = cfg
        .lines()
        .find_map(|s| s.strip_prefix("home = "))
        .context("runtime missing")?;
    let mut paths = vec![home.into(), venv.join("Scripts")];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut cmd = Command::new(env.join("gigaam-worker.exe"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .arg(env)
        .current_dir(root)
        .env("PATH", std::env::join_paths(paths)?)
        .env("PYTHONHOME", home)
        .env("PYTHONPATH", venv.join("Lib/site-packages"))
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONUTF8", "1")
        .env("PYTHONSAFEPATH", "1")
        .env("OMP_NUM_THREADS", "2")
        .env("MKL_NUM_THREADS", "2")
        .env("TEMP", root)
        .env("TMP", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    for actor in actors {
        let d = root.join(actor);
        let mut items: Vec<Item> = serde_json::from_slice(&fs::read(d.join("index.json"))?)?;
        if d.join("vectors.json").is_file() {
            continue;
        }
        for i in &mut items {
            writeln!(
                input,
                "{}",
                serde_json::json!({"path":i.wav,"operation":"speaker"})
            )?;
            loop {
                let line = out.next().context("stopped")??;
                if let Some(data) = line.strip_prefix("GIGAAM\t") {
                    let data: serde_json::Value = serde_json::from_str(data)?;
                    i.vector = serde_json::from_value(data["vector"].clone())
                        .with_context(|| data.to_string())?;
                    ensure!(i.vector.len() == 256);
                    normalize(&mut i.vector)?;
                    break;
                }
            }
        }
        save(&d.join("vectors.json"), serde_json::to_vec(&items)?)?;
        println!("{actor}: {} vectors", items.len());
    }
    drop(input);
    ensure!(child.wait()?.success());
    Ok(())
}
fn normalize(v: &mut [f32]) -> Result<()> {
    let n = dot(v, v).sqrt();
    ensure!(n > 0.0 && n.is_finite());
    for x in v {
        *x /= n;
    }
    Ok(())
}
fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
