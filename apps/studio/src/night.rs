//! Run one comparison without overlapping two PyTorch processes. On this
//! workstation a game can leave 18 GiB of physical RAM free but less than
//! 1 GiB of commit. Capacity is checked again by the synthesis worker.
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use voice_engine::qwen::{available, generator};
pub use voice_engine::qwen::{synth, worker};

pub fn run(root: &Path, dry: bool) -> Result<()> {
    let dir = root.join("qwen");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("night.lock"))?;
    lock.try_lock().context("Уже идёт сравнение Qwen")?;
    let start = Instant::now();
    for fixed in [true, false] {
        for score in [false, true] {
            if score && dry {
                continue;
            }
            let mut cmd = if score {
                let mut c = Command::new(env::current_exe()?);
                c.arg("--compare-qwen");
                c
            } else {
                generator(root, false)?
            };
            let threads = if score { "2" } else { "4" };
            cmd.env("CUDA_VISIBLE_DEVICES", "-1")
                .env("OMP_NUM_THREADS", threads)
                .env("MKL_NUM_THREADS", threads);
            if fixed {
                cmd.arg("--fixed");
            }
            if dry {
                cmd.arg("--dry-run");
            }
            let mut waiting = false;
            loop {
                ensure!(
                    !dir.join("STOP").exists() && !root.join("cast100/stop-analysis").exists(),
                    "Остановка по запросу"
                );
                ensure!(
                    start.elapsed().as_secs() < 8 * 3600,
                    "Вышло время ожидания памяти"
                );
                if !dry && available()? <= 14u64 << 30 {
                    if !waiting {
                        eprintln!(
                            "Ожидаю свободные 14 ГиБ памяти, доступно {} МиБ",
                            available()? >> 20
                        );
                        waiting = true;
                    }
                    std::thread::sleep(Duration::from_secs(20));
                    continue;
                }
                eprintln!(
                    "{} · {}",
                    if score {
                        "Оценка"
                    } else {
                        "Синтез"
                    },
                    if fixed {
                        "постоянный образец"
                    } else {
                        "все режимы"
                    }
                );
                let status = cmd.status()?;
                if !score && !dry && status.code() == Some(75) {
                    waiting = false;
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                }
                ensure!(status.success(), "Ошибка этапа {status}");
                break;
            }
        }
    }
    Ok(())
}
