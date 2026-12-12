//! Compare the vendored engine module without opening or building the game.
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "Set VICTORY_SRC_DIR to an absolute path to the VIctory checkout"]
fn victory_matches_engine() {
    let source = PathBuf::from(env::var_os("VICTORY_SRC_DIR").expect("VICTORY_SRC_DIR"));
    assert!(source.is_absolute());
    let snapshot = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("victory/engine");
    let engine = source.join("crates/victory-hle/src/modules/apu");
    for relative in [
        "voice.rs",
        "voice/files.rs",
        "voice/relay.rs",
        "voice/tests.rs",
        "voice/tests/physical.rs",
    ] {
        let text = |path: PathBuf| fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert!(
            text(snapshot.join(relative)) == text(engine.join(relative)),
            "Update the VIctory snapshot: {relative}"
        );
    }
}
