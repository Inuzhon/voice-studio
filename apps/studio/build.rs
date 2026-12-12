use std::{env, fmt::Write, fs, path::Path, process::Command};

fn npm(args: &[&str]) {
    #[cfg(windows)]
    let mut command = {
        let mut shell = Command::new("cmd.exe");
        shell.args(["/d", "/c", "npm.cmd"]);
        shell
    };
    #[cfg(not(windows))]
    let mut command = Command::new("npm");

    let status = command
        .current_dir("web")
        .args(args)
        .status()
        .expect("Install Node.js 24 and npm to build Voice Studio");
    assert!(status.success(), "npm {} failed in web/", args.join(" "));
}

fn main() {
    for input in [
        "build.rs",
        "web/src",
        "web/index.html",
        "web/package.json",
        "web/package-lock.json",
        "web/vite.config.ts",
        "web/tsconfig.json",
    ] {
        println!("cargo:rerun-if-changed={input}");
    }

    let lock = Path::new("web/package-lock.json")
        .metadata()
        .unwrap()
        .modified()
        .unwrap();
    let installed = fs::metadata("web/node_modules/.package-lock.json")
        .and_then(|meta| meta.modified())
        .ok();
    if installed.is_none_or(|date| date < lock) || !Path::new("web/node_modules/vite").exists() {
        npm(&["ci", "--no-audit", "--no-fund"]);
    }

    // Cargo profiles are isolated from each other and from a running Vite preview.
    let out = env::var_os("OUT_DIR").unwrap();
    let out = Path::new(&out);
    let dist = out.join("studio");
    npm(&[
        "run",
        "build",
        "--",
        "--outDir",
        dist.to_str().unwrap(),
        "--emptyOutDir",
    ]);
    let mut files: Vec<_> = fs::read_dir(dist.join("assets"))
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    let mut table = String::from("static ASSETS: &[(&str, &str, &[u8])] = &[\n");
    for name in files {
        let mime = match name.rsplit('.').next() {
            Some("js") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            _ => panic!("Missing MIME type for {name}"),
        };
        writeln!(
            table,
            "    ({:?}, {mime:?}, include_bytes!({:?})),",
            format!("/assets/{name}"),
            format!("studio/assets/{name}")
        )
        .unwrap();
    }
    table.push_str("];\n");
    fs::write(out.join("assets.rs"), table).unwrap();
}
