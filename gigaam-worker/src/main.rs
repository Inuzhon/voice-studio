//! The official GigaAM engine runs in a separate process. The studio itself
//! starts without Python and survives if a model cannot be loaded.
mod speaker;
use anyhow::{Context, Result, ensure};
use pyo3::{prelude::*, types::PyDict};
use serde_json::json;
use std::{
    io::{BufRead, Write},
    path::PathBuf,
};

fn main() -> Result<()> {
    let root = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .context("Expected GigaAM directory")?,
    );
    let weights = root.join("weights");
    ensure!(
        weights.join("v4_ctc.ckpt").is_file(),
        "Нет весов GigaAM v4 CTC"
    );
    let model = Python::attach(|py| -> PyResult<_> {
        let options = PyDict::new(py);
        options.set_item("device", "cpu")?;
        options.set_item("download_root", weights.to_string_lossy())?;
        options.set_item("fp16_encoder", false)?;
        let result = py
            .import("gigaam")?
            .call_method("load_model", ("v4_ctc",), Some(&options));
        result.map(|v| v.unbind()).inspect_err(|e| e.print(py))
    })?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    while let Ok(request) = rx.recv_timeout(std::time::Duration::from_secs(90)) {
        let request = serde_json::from_str::<serde_json::Value>(&request)?;
        let path = request["path"].as_str().context("Нет пути WAV")?;
        let result = Python::attach(|py| -> PyResult<_> {
            if request["operation"] == "speaker" {
                let vector = speaker::extract(py, &root, std::path::Path::new(path))?;
                return Ok(json!({"vector":vector}));
            }
            let kwargs = PyDict::new(py);
            kwargs.set_item("word_timestamps", true)?;
            let response = model
                .bind(py)
                .call_method("transcribe", (path,), Some(&kwargs))?;
            let result = if response.is_instance_of::<PyDict>() {
                response.get_item("raw")?
            } else {
                response
            };
            let text = result.getattr("text")?.extract::<String>()?;
            let mut words = vec![];
            let data = result.getattr("words")?;
            if !data.is_none() {
                for w in data.try_iter()? {
                    let w = w?;
                    let word = w.getattr("text")?.extract::<String>()?;
                    let start = w.getattr("start")?.extract::<f64>()?;
                    let end = w.getattr("end")?.extract::<f64>()?;
                    words.push(json!({"text":word,"start":start,"end":end}));
                }
            }
            Ok(json!({"text":text,"words":words}))
        });
        let value = result.unwrap_or_else(|e| json!({"error":e.to_string()}));
        println!("GIGAAM\t{value}");
        std::io::stdout().flush()?;
    }
    Ok(())
}
