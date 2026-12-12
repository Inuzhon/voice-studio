//! WeSpeaker ResNet34-LM, matching the upstream CLI's PCM16 scale, Hamming
//! filterbanks and per-utterance mean subtraction. One CPU session per worker.
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    sync::PyOnceLock,
    types::{PyBytes, PyDict},
};
use std::path::Path;

const MODEL: &str = "voxceleb_resnet34_LM.onnx";
const SHA256: &str = "7bb2f06e9df17cdf1ef14ee8a15ab08ed28e8d0ef5054ee135741560df2ec068";
static SESSION: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

fn open(py: Python<'_>, root: &Path) -> PyResult<Py<PyAny>> {
    let path = root
        .parent()
        .ok_or_else(|| PyValueError::new_err("Не найдена папка моделей"))?
        .join("speaker")
        .join(MODEL);
    if std::fs::metadata(&path)?.len() != 26_530_309 {
        return Err(PyValueError::new_err("Неверный размер модели WeSpeaker"));
    }
    let bytes = PyBytes::new(py, &std::fs::read(path)?);
    let digest: String = py
        .import("hashlib")?
        .call_method1("sha256", (&bytes,))?
        .call_method0("hexdigest")?
        .extract()?;
    if digest != SHA256 {
        return Err(PyValueError::new_err("Не совпала SHA-256 модели WeSpeaker"));
    }
    let ort = py.import("onnxruntime")?;
    let options = ort.call_method0("SessionOptions")?;
    options.setattr("intra_op_num_threads", 2)?;
    options.setattr("inter_op_num_threads", 1)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("sess_options", options)?;
    kwargs.set_item("providers", vec!["CPUExecutionProvider"])?;
    let session = ort.call_method("InferenceSession", (bytes,), Some(&kwargs))?;
    for (getter, name, last) in [("get_inputs", "feats", 80), ("get_outputs", "embs", 256)] {
        let value = session.call_method0(getter)?.get_item(0)?;
        if value.getattr("name")?.extract::<String>()? != name
            || value.getattr("shape")?.get_item(-1)?.extract::<i32>()? != last
            || value.getattr("type")?.extract::<String>()? != "tensor(float)"
        {
            return Err(PyValueError::new_err("Неподдерживаемый граф WeSpeaker"));
        }
    }
    Ok(session.unbind())
}

/// One raw 256-dimensional embedding. The caller handles comparisons.
pub fn extract(py: Python<'_>, root: &Path, file: &Path) -> PyResult<Vec<f32>> {
    let session = SESSION.get_or_try_init(py, || open(py, root))?.bind(py);
    // GigaAM's loader uses FFmpeg to return normalized float32 mono at 16 kHz.
    let wav = py.import("gigaam")?.call_method1("load_audio", (file,))?;
    let n: usize = wav.call_method0("numel")?.extract()?;
    if !(4_000..=480_000).contains(&n) {
        return Err(PyValueError::new_err(
            "Для сравнения голосов нужна запись от 0,25 до 30 секунд",
        ));
    }
    let peak = wav
        .call_method0("abs")?
        .call_method0("max")?
        .call_method0("item")?
        .extract::<f32>()?;
    if !peak.is_finite() || peak < 0.0001 {
        return Err(PyValueError::new_err("Пустая или повреждённая запись"));
    }
    let pcm = wav
        .call_method1("mul", (32768.0,))?
        .call_method1("unsqueeze", (0,))?;
    let config = PyDict::new(py);
    config.set_item("sample_frequency", 16000.0)?;
    config.set_item("num_mel_bins", 80)?;
    config.set_item("frame_length", 25.0)?;
    config.set_item("frame_shift", 10.0)?;
    config.set_item("window_type", "hamming")?;
    config.set_item("dither", 0.0)?;
    config.set_item("subtract_mean", true)?;
    let feats = py
        .import("torchaudio.compliance.kaldi")?
        .call_method("fbank", (pcm,), Some(&config))?
        .call_method1("unsqueeze", (0,))?
        .call_method0("contiguous")?
        .call_method0("numpy")?;
    let inputs = PyDict::new(py);
    inputs.set_item("feats", feats)?;
    let vector: Vec<f32> = session
        .call_method1("run", (vec!["embs"], inputs))?
        .get_item(0)?
        .get_item(0)?
        .call_method0("tolist")?
        .extract()?;
    if vector.len() != 256
        || vector.iter().any(|v| !v.is_finite())
        || vector.iter().all(|v| *v == 0.0)
    {
        return Err(PyValueError::new_err("Недействительный вектор WeSpeaker"));
    }
    Ok(vector)
}
