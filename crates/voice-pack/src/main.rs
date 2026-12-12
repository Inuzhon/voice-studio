//! Standalone unpacker. No studio configuration, engine, models or network required.
use anyhow::{Context, Result, bail};
use std::{
    io::{self, Write},
    path::PathBuf,
};
use voice_core::archive::{Format, portable::restore};
fn ask(prompt: &str) -> Result<String> {
    print!("{prompt} ");
    io::stdout().flush()?;
    let mut value = String::new();
    io::stdin().read_line(&mut value)?;
    let value = value.trim().trim_matches('"');
    anyhow::ensure!(!value.is_empty(), "Отменено");
    Ok(value.into())
}
fn run(args: &[String]) -> Result<()> {
    let (game, kind, out) = match args {
        [] => (
            ask("Папка исходной игры")?,
            ask(
                "Формат (vodka / victory / overlay для Mandy и Kuma / vise для VISE VFS / game для копии игры)",
            )?,
            ask("Путь к новой папке результата")?,
        ),
        [game, kind, out] => (game.clone(), kind.clone(), out.clone()),
        _ => bail!("voice-pack.exe <папка игры> <vodka|victory|overlay|vise|game> <новая папка>"),
    };
    let format = match kind.as_str() {
        "vodka" => Format::Vodka,
        "victory" => Format::Victory,
        "overlay" => Format::Overlay,
        "vise" => Format::Vise,
        "game" => Format::Game,
        _ => bail!("Ожидается vodka, victory, overlay, vise или game"),
    };
    let file = std::env::current_exe()?.with_file_name("voice.vvp");
    let result = restore(
        &file,
        &PathBuf::from(game),
        format,
        &PathBuf::from(out),
        |s| println!("{s}"),
    )
    .context("Не удалось собрать пакет из voice.vvp рядом с программой")?;
    println!("Готово · {}", result.display());
    Ok(())
}
fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let result = run(&args);
    if let Err(e) = &result {
        eprintln!("{e:#}")
    }
    if args.is_empty() {
        let _ = ask("Нажми Enter для выхода");
    }
    if result.is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
