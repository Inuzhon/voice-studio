//! Compare the vendored engine module without opening or building the game.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn sources(root: &Path) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("voice.rs")];
    let mut dirs = vec![PathBuf::from("voice")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(root.join(&dir)).unwrap() {
            let entry = entry.unwrap();
            let path = dir.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                paths.push(path);
            }
        }
    }
    paths.sort();
    paths
}

#[test]
#[ignore = "Set VICTORY_SRC_DIR to an absolute path to the VIctory checkout"]
fn victory_matches_engine() {
    let source = PathBuf::from(env::var_os("VICTORY_SRC_DIR").expect("VICTORY_SRC_DIR"));
    assert!(source.is_absolute());
    let snapshot = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("victory/engine");
    let engine = source.join("crates/victory-hle/src/modules/apu");
    let files = sources(&engine);
    assert_eq!(files, sources(&snapshot));
    for relative in &files {
        let text = |path: PathBuf| fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert!(
            text(snapshot.join(relative)) == text(engine.join(relative)),
            "Update the VIctory snapshot: {}",
            relative.display()
        );
    }
}
