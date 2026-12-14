//! Local inference client. Model dependencies stay in the worker binary.
mod client;
pub use client::{command, enabled, execute, worker};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

/// Bound both physical memory and available Windows commit before loading weights.
#[cfg(windows)]
pub fn available_memory() -> anyhow::Result<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the OS fills the local, correctly sized structure.
    anyhow::ensure!(
        unsafe { GlobalMemoryStatusEx(&mut m) } != 0,
        "GlobalMemoryStatusEx"
    );
    Ok(m.ullAvailPageFile.min(m.ullAvailPhys))
}

#[cfg(not(windows))]
pub fn available_memory() -> anyhow::Result<u64> {
    anyhow::bail!("Требуется Windows")
}

pub const FILES: &str = include_str!("../model-files.txt");
pub const GIGAAM: &str = "gigaam/onnx/v4_ctc.onnx";
pub const GIGAAM_URL: &str = "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/fd46e027c4be9f94f56d2aa53443aacf7dad340d/";

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Model {
    Qwen,
    Qwen17,
    Vox,
}

impl Model {
    pub fn folder(self) -> &'static str {
        match self {
            Self::Qwen => "qwen/weights/",
            Self::Qwen17 => "qwen/weights-1.7b/",
            Self::Vox => "vox/weights/",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
pub enum Request {
    Speech {
        path: PathBuf,
    },
    Speaker {
        path: PathBuf,
    },
    Emotion {
        path: PathBuf,
    },
    Synth {
        model: Model,
        #[serde(default)]
        cuda: bool,
        text: String,
        #[serde(default)]
        style: String,
        reference: Option<PathBuf>,
        output: PathBuf,
        seed: u32,
    },
}
