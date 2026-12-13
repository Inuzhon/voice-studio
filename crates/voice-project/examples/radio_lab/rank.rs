use super::*;
use super::{
    record::{Job, Voices},
    scan::Obs,
};
use voice_analysis::radio_join::{Joined, assemble};

pub struct Source {
    pub job: Job,
    pub obs: Obs,
    pub pcm: Vec<f32>,
}
pub struct Bank {
    pub whole: Source,
    pub parts: Vec<[Source; 3]>,
}
#[derive(Clone, Debug)]
pub struct Choice {
    pub tones: Vec<usize>,
    pub loss: f64,
    pub speed: f64,
    pub error: f64,
}

pub fn cosine(a: &[f32], b: &[f32]) -> Option<f64> {
    if a.len() != 256 || b.len() != 256 {
        return None;
    }
    let mut cross = 0.;
    let mut aa = 0.;
    let mut bb = 0.;
    for (&x, &y) in a.iter().zip(b) {
        cross += x * y;
        aa += x * x;
        bb += y * y;
    }
    let norm = (aa * bb).sqrt();
    (norm > 1e-8).then(|| f64::from((cross / norm).clamp(-1., 1.)))
}

fn path(run: &Path, j: &Job) -> PathBuf {
    run.join("decoded").join(format!("{}.json", j.key))
}
fn load(run: &Path, job: Job) -> Result<Source> {
    let p = path(run, &job);
    let obs: Obs = parse(&p)?;
    let receipt: record::Receipt = parse(&run.join("takes").join(format!("{}.json", job.key)))?;
    ensure!(receipt.job == job && receipt.hash == obs.mp3);
    let pcm = scan::read_audio(&p.with_extension("wav"), &obs)?;
    Ok(Source { job, obs, pcm })
}
pub fn ready(run: &Path, line: &Line, v: &Voices) -> bool {
    path(run, &Job::whole(v, line)).is_file()
        && (0..line.parts.len()).all(|i| {
            TONES
                .iter()
                .all(|tone| path(run, &Job::fragment(v, line, i, tone)).is_file())
        })
}
impl Bank {
    pub fn load(run: &Path, line: &Line, v: &Voices) -> Result<Self> {
        let whole = load(run, Job::whole(v, line))?;
        let mut parts = Vec::new();
        for index in 0..line.parts.len() {
            let src = |tone| load(run, Job::fragment(v, line, index, tone));
            parts.push([src(TONES[0])?, src(TONES[1])?, src(TONES[2])?]);
        }
        Ok(Self { whole, parts })
    }
    pub fn pick(&self, t: &[usize]) -> Vec<&Source> {
        self.parts
            .iter()
            .zip(t)
            .map(|(bank, &i)| &bank[i])
            .collect()
    }
    pub fn build(&self, t: &[usize], gaps: &[u32]) -> Result<Joined> {
        let raw = self
            .pick(t)
            .into_iter()
            .map(|p| p.pcm.clone())
            .collect::<Vec<_>>();
        assemble(&raw, gaps)
    }
    pub fn rank(&self, line: &Line, gaps: &[u32], target: usize) -> Result<Vec<Choice>> {
        let mut out = vec![];
        // A drop from urgent to calm can give away a perfect silent join.
        // Audition complete readings in each register, never a mixture.
        for n in 0..TONES.len() {
            let ids = vec![n; self.parts.len()];
            let chosen = self.pick(&ids);
            let Ok(mix) = self.build(&ids, gaps) else {
                continue;
            };
            let speed = mix.audio.len() as f64 / target as f64;
            let cost = timing(speed);
            let error = chosen.iter().map(|x| x.obs.wer.min(1.0)).sum::<f64>();
            let tags = chosen.iter().filter(|x| x.job.tone != line.tone).count() as f64
                / chosen.len() as f64;
            let mut loss = cost + error * 2.8 + tags * 0.24;
            for (p, s) in chosen.windows(2).zip(&mix.joins) {
                let a = &p[0].obs;
                let b = &p[1].obs;
                if a.pitch > 0. && b.pitch > 0. {
                    loss += ((f64::from(a.pitch / b.pitch).log2().abs() - 0.10).max(0.) * 1.15)
                        .min(0.65);
                }
                if let Some(sim) = cosine(&a.vector, &b.vector) {
                    loss += (0.78 - sim).max(0.) * 0.54;
                }
                loss += f64::from(s.risk) * 1.5 + f64::from(s.level_delta_db) * 0.02;
            }
            out.push(Choice {
                tones: ids,
                loss,
                speed,
                error,
            });
        }
        out.sort_by(|x, y| x.loss.total_cmp(&y.loss));
        ensure!(!out.is_empty(), "Нет сочетаний с сигналом");
        Ok(out)
    }
}

fn timing(speed: f64) -> f64 {
    (speed - 1.).max(0.) * 0.58
        + (speed - 1.18).max(0.) * 2.9
        + (0.76 - speed).max(0.) * 0.6
        + if speed > 1.25 { 0.35 } else { 0. }
}
pub fn gaps(line: &Line) -> Vec<u32> {
    line.parts
        .iter()
        .take(line.parts.len() - 1)
        .map(|text| {
            // Fragments without punctuation continue the same clause.
            // The TTS recording already contains a natural release.
            let base = if text.ends_with(['.', '!', '?']) {
                86
            } else if text.ends_with(['—', '–']) {
                42
            } else if text.ends_with(',') {
                46
            } else {
                32
            };
            if line.ms < 1900 || line.tone == "urgent" {
                (base * 2 / 3).max(32)
            } else {
                base
            }
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn less_time_stretch_is_better() {
        assert!(timing(0.96) < timing(1.15));
        assert!(timing(1.19) + 0.4 < timing(1.4));
    }
    #[test]
    fn low_audio_does_not_make_two_voices_identical() {
        assert_eq!(cosine(&[], &[]), None);
        assert_eq!(cosine(&[0.; 256], &[0.; 256]), None);
        assert_eq!(cosine(&[1.; 256], &[-1.; 256]), Some(-1.));
    }
}
