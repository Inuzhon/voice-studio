//! Cross-check raw packets against the independent OpenRage Ogg and PCM exports.
use super::{
    Config, Line,
    awc::{FRAME, SKIP},
    command, run,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

pub fn export(c: &Config, awc: &Path, dir: &Path) -> Result<()> {
    for name in ["opus", "wav"] {
        let mut cmd = command(&c.cli);
        cmd.args(["awc", "export"])
            .arg(awc)
            .arg(dir.join(name))
            .arg("--game")
            .arg(&c.game);
        if name == "wav" {
            cmd.arg("--wav");
        }
        run(&mut cmd)?;
    }
    Ok(())
}
// OpenRage emits Ogg pages with whole packets. Continuations, a missing end
// trim, wrong streams or malformed lacing are rejected instead of inferring a match.
fn ogg(ogg: &[u8], line: &Line, packets: &[&[u8]]) -> Result<()> {
    let mut at = 0;
    let mut sequence = 0;
    let mut number = 0;
    let mut end = false;
    while at < ogg.len() {
        let h = ogg.get(at..at + 27).context("Обрезан заголовок Ogg")?;
        ensure!(
            !end && h.starts_with(b"OggS\0") && h[5] & 1 == 0,
            "Неверная страница Ogg"
        );
        ensure!(
            h[14..18] == line.stream.to_le_bytes() && h[18..22] == u32::to_le_bytes(sequence),
            "Неверный номер потока или страницы"
        );
        end = h[5] & 4 != 0;
        if end {
            ensure!(
                h[6..14] == (u64::from(SKIP) + u64::from(line.samples)).to_le_bytes(),
                "Не совпала длительность Ogg"
            )
        }
        sequence += 1;
        at += 27;
        let laces = ogg
            .get(at..at + h[26] as usize)
            .context("Обрезана таблица Ogg")?;
        at += laces.len();
        let mut len = 0;
        for &n in laces {
            len += n as usize;
            if n == 255 {
                continue;
            }
            let b = ogg.get(at..at + len).context("Обрезан пакет Ogg")?;
            match number {
                0 => ensure!(
                    b.starts_with(b"OpusHead\x01\x01")
                        && b.get(10..12) == Some((SKIP as u16).to_le_bytes().as_slice()),
                    "Не совпали каналы или pre-skip"
                ),
                1 => ensure!(b.starts_with(b"OpusTags")),
                _ => ensure!(
                    packets.get(number - 2) == Some(&b),
                    "Расхождение AWC и Ogg в пакете {}",
                    number - 2
                ),
            }
            number += 1;
            at += len;
            len = 0;
        }
        ensure!(len == 0, "Ожидались полные пакеты на странице")
    }
    ensure!(
        end && number == packets.len() + 2,
        "Неверное количество пакетов Ogg"
    );
    Ok(())
}
#[derive(Default)]
pub struct Metrics {
    streams: usize,
    exact: usize,
    count: usize,
    delta: u32,
    mae: f64,
    no_skip_mae: f64,
}
impl Metrics {
    pub fn check(&mut self, dir: &Path, line: &Line, packets: &[&[u8]]) -> Result<()> {
        let opus = dir.join(format!("opus/{:08X}.opus", line.stream));
        ogg(&fs::read(&opus)?, line, packets)?;
        let pcm = run(command("ffmpeg")
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-flags2",
                "+skip_manual",
                "-c:a",
                "libopus",
                "-i",
            ])
            .arg(opus)
            .args([
                "-map",
                "0:a:0",
                "-c:a",
                "pcm_s16le",
                "-f",
                "s16le",
                "pipe:1",
            ]))?;
        ensure!(
            pcm.len() == packets.len() * FRAME as usize * 2,
            "libopus {} байт PCM для {} пакетов, проверь skip_manual",
            pcm.len(),
            packets.len()
        );
        let wav = dir.join(format!("wav/{:08X}.wav", line.stream));
        let mut wav = hound::WavReader::open(wav)?;
        ensure!(
            wav.spec().sample_rate == 48000
                && wav.spec().channels == 1
                && wav.duration() == line.samples
                && wav.spec().bits_per_sample == 16
        );
        let sample = |i: usize| i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]);
        let mut delta = 0u32;
        let (mut mae, mut no_skip) = (0f64, 0f64);
        for (i, s) in wav.samples::<i16>().enumerate() {
            let val = s?;
            let diff = sample(i + SKIP as usize).abs_diff(val);
            delta = delta.max(u32::from(diff));
            mae += f64::from(diff);
            no_skip += f64::from(sample(i).abs_diff(val));
        }
        ensure!(
            mae == 0. || mae < no_skip,
            "{}: сдвиг {SKIP} не улучшил согласование: {} / {}",
            line.id,
            mae,
            no_skip
        );
        self.streams += 1;
        self.count += line.samples as usize;
        self.exact += usize::from(delta == 0);
        self.delta = self.delta.max(delta);
        self.mae += mae;
        self.no_skip_mae += no_skip;
        Ok(())
    }
    pub fn report(&self) {
        if self.streams > 0 {
            println!(
                "OpenRage Ogg verified={} PCM exact={} samples={} max_delta={} MAE(skip={SKIP})={:.6} MAE(skip=0)={:.6}",
                self.streams,
                self.exact,
                self.count,
                self.delta,
                self.mae / self.count as f64,
                self.no_skip_mae / self.count as f64
            );
        }
    }
}
