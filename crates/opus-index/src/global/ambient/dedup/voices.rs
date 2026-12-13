//! Decode only the shortlisted main-catalogue lines into a separate staging
//! directory. The Studio cache and the game archives stay read-only.
use super::*;
use voice_core::audio;
const LIMIT: u64 = 8_000_000_000;
const BATCH: usize = 24;
const READY: &str = "id\thz\tsamples\twavSamples\tbytes\thash\n";

struct Job {
    id: String,
    hz: u16,
    samples: u32,
    ogg: Vec<u8>,
}
struct Session {
    dir: PathBuf,
    voices: PathBuf,
    queue: Vec<Job>,
    manifest: String,
    count: usize,
    bytes: u64,
    total: usize,
}
impl Session {
    fn flush(&mut self) -> Result<()> {
        if self.queue.is_empty() {
            return Ok(());
        }
        let tmp = tempfile::Builder::new()
            .prefix(".decode-")
            .tempdir_in(&self.dir)?;
        let mut cmd = crate::command("ffmpeg");
        cmd.current_dir(tmp.path()).args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-n",
            "-filter_threads",
            "1",
        ]);
        for (i, job) in self.queue.iter().enumerate() {
            let file = format!("{i}.ogg");
            fs::write(tmp.path().join(&file), &job.ogg)?;
            cmd.args([
                "-threads",
                "1",
                "-flags2",
                "+skip_manual",
                "-c:a",
                "libopus",
                "-f",
                "ogg",
                "-i",
                &file,
            ]);
        }
        for (i, job) in self.queue.iter().enumerate() {
            let filter = format!(
                "atrim=start_sample={}:end_sample={},asetrate={},aresample=48000",
                awc::SKIP,
                job.samples + awc::SKIP,
                job.hz
            );
            cmd.args([
                "-map",
                &format!("{i}:a:0"),
                "-af",
                &filter,
                "-threads",
                "1",
                "-c:a",
                "pcm_s16le",
                "-f",
                "s16le",
                &format!("{i}.pcm"),
            ]);
        }
        crate::run(&mut cmd)?;
        for (i, job) in self.queue.drain(..).enumerate() {
            let pcm = fs::read(tmp.path().join(format!("{i}.pcm")))?;
            let expected = (job.samples as u64 * 48000).div_ceil(job.hz as u64);
            ensure!(
                !pcm.is_empty()
                    && pcm.len().is_multiple_of(2)
                    && (pcm.len() as u64 / 2).abs_diff(expected) <= 1,
                "Неверная длительность {} · ожидалось {expected}, получено {}",
                job.id,
                pcm.len() / 2
            );
            let samples = pcm
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(i16::from_le_bytes)
                .collect::<Vec<_>>();
            let wave = audio::encoded(&samples)?;
            self.bytes += wave.len() as u64;
            ensure!(self.bytes <= LIMIT, "Исчерпан лимит WAV 8 ГБ");
            let file = self.voices.join(format!("{}.wav", job.id));
            let hash = blake3::hash(&wave);
            if file.try_exists()? {
                ensure!(
                    file.canonicalize()? == file && digest(&file)? == hash.to_string(),
                    "Уже есть другой файл {}",
                    job.id
                );
            } else {
                let mut stage = tempfile::NamedTempFile::new_in(&self.voices)?;
                stage.write_all(&wave)?;
                stage.persist_noclobber(file)?;
            }
            writeln!(
                self.manifest,
                "{}\t{}\t{}\t{}\t{}\t{hash}",
                job.id,
                job.hz,
                job.samples,
                samples.len(),
                wave.len()
            )?;
            self.count += 1;
        }
        checkpoint(&self.dir.join("voice-ready.tsv"), self.manifest.as_bytes())?;
        if self.count.is_multiple_of(240) || self.count == self.total {
            eprintln!("Голоса {}/{} · {} байт", self.count, self.total, self.bytes);
        }
        Ok(())
    }
}
pub(super) fn run(c: &Config, dir: &Path) -> Result<()> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("voice-wav.lock"))?;
    lock.try_lock().context("Уже идёт декодирование")?;
    let file = dir.join("voice-needed.tsv");
    ensure!(file.canonicalize()? == file && file.metadata()?.len() <= 512 * 1024);
    let content = fs::read_to_string(&file)?;
    let mut rows = content.trim_start_matches('\u{feff}').lines();
    ensure!(rows.next() == Some("id"), "Нужна единственная колонка id");
    let mut ids = BTreeSet::new();
    for id in rows {
        ensure!(
            id.len() == 24
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && ids.insert(id.to_owned()),
            "Повтор или ошибка кода {id}"
        );
    }
    ensure!((1..=15_000).contains(&ids.len()));
    let tag = serde_json::to_vec(
        &serde_json::json!({"version":1,"selection":blake3::hash(content.as_bytes()).to_string(),"source":signature(c,"main")?}),
    )?;
    super::report(&dir.join("voice-sources.json"), &tag)?;
    let voices = subdir(dir, "voice-wav")?;
    let meta = dir.join("voice-ready.tsv");
    let mut s = Session {
        dir: dir.to_owned(),
        voices,
        queue: vec![],
        manifest: READY.into(),
        count: 0,
        bytes: 0,
        total: ids.len(),
    };
    if meta.try_exists()? {
        ensure!(meta.canonicalize()? == meta && meta.metadata()?.len() < 4 << 20);
        s.manifest = fs::read_to_string(&meta)?;
        ensure!(s.manifest.starts_with(READY) && s.manifest.ends_with('\n'));
        for row in s.manifest.lines().skip(1) {
            let cols = row.split('\t').collect::<Vec<_>>();
            ensure!(cols.len() == 6 && ids.remove(cols[0]));
            let file = s.voices.join(format!("{}.wav", cols[0]));
            ensure!(
                file.canonicalize()? == file && digest(&file)? == cols[5],
                "Изменился {}",
                cols[0]
            );
            s.bytes += file.metadata()?.len();
            s.count += 1;
        }
    }
    eprintln!(
        "Оригиналы {}/{} · к обработке {}",
        s.count,
        s.total,
        ids.len()
    );
    if !ids.is_empty() {
        visit_main(c, &ids, 0, |r, data| {
            let (packets, hz) = awc::parse_with_rate(data, r.stream, r.samples)?;
            ensure!((8000..=48000).contains(&hz), "Недопустимая частота {hz}");
            s.queue.push(Job {
                id: r.id.clone(),
                hz,
                samples: r.samples,
                ogg: audit::ogg(&packets)?,
            });
            if s.queue.len() >= BATCH {
                s.flush()?;
            }
            Ok(())
        })?;
        s.flush()?;
    }
    ensure!(s.count == s.total && s.bytes <= LIMIT && fs::read_to_string(file)? == content);
    eprintln!(
        "Подтверждено {} голосов · {} байт · BLAKE3 {}",
        s.count,
        s.bytes,
        blake3::hash(s.manifest.as_bytes())
    );
    Ok(())
}
