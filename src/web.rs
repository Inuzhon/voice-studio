use anyhow::{Context, Result};

include!(concat!(env!("OUT_DIR"), "/assets.rs"));
const INDEX: &str = include_str!(concat!(env!("OUT_DIR"), "/studio/index.html"));

pub fn get(url: &str, token: &str) -> Result<(&'static str, Vec<u8>)> {
    let path = url.split('?').next().unwrap_or_default();
    if path == "/" || (path == "/leads" && !token.is_empty()) {
        return Ok((
            "text/html; charset=utf-8",
            INDEX.replace("__SESSION__", token).into_bytes(),
        ));
    }
    let (_, mime, bytes) = ASSETS
        .iter()
        .find(|(route, _, _)| *route == path)
        .context("Нет страницы")?;
    Ok((mime, bytes.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ui_separates_sessions_and_only_serves_compiled_assets() {
        let owner = String::from_utf8(get("/leads", "owner-token").unwrap().1).unwrap();
        assert!(owner.contains("content=\"owner-token\""));
        let guest = String::from_utf8(get("/", "").unwrap().1).unwrap();
        assert!(guest.contains("name=\"session\" content=\"\""));
        assert!(!guest.contains("owner-token"));
        for ext in [".css", ".js"] {
            assert!(
                ASSETS
                    .iter()
                    .any(|(path, _, _)| path.ends_with(ext) && guest.contains(path))
            );
        }
        for (path, mime, bytes) in ASSETS {
            let response = get(path, "").unwrap();
            assert_eq!(response.0, *mime);
            assert!(!bytes.is_empty());
            assert_eq!(response.1, *bytes);
        }
        for path in ["/leads", "/.env", "/assets/../index.html", "/src/main.tsx"] {
            assert!(get(path, "").is_err());
        }
    }
}
