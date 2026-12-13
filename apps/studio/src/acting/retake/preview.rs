//! Portable listening page for a local session, including competing takes.
//! Keep the JSON inside a data element and render text with DOM textContent.
use super::*;

fn page(report: &Value) -> Result<String> {
    let data = serde_json::to_string(report)?.replace('<', "\\u003c");
    Ok(include_str!("listen.html").replacen("RETAKE_JSON", &data, 1))
}

pub(super) fn publish(s: &Session) -> Result<()> {
    let mut report = read(&s.dir.join("results.json"))?;
    ensure!(report["base"] == s.base && report["run"] == s.run);
    for row in report["rows"].as_array_mut().context("Нет результатов")? {
        let id = crate::arg(row, "id")?.to_owned();
        ensure!(hex(&id, 24));
        if row["neighbour"] == true {
            row["sourceAvailable"] = json!(
                s.st.config
                    .root
                    .join("clips")
                    .join(&id)
                    .join("original.wav")
                    .is_file()
            );
        }
    }
    voice_live::atomic(&s.dir.join("listen.html"), page(&report)?.as_bytes(), true)
}

#[test]
fn caption_cannot_close_json_element() -> Result<()> {
    let malicious = json!({"text":"</script><img src=x onerror=alert(1)> & «слово»"});
    let html = page(&malicious)?;
    assert!(!html.contains("<img src=x"));
    let encoded = html
        .split_once("id=\"data\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    assert_eq!(serde_json::from_str::<Value>(encoded)?, malicious);
    Ok(())
}
