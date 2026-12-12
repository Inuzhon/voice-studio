//! VVP1 stores fixed archive ids and ordered, bounded XOR differences.
//! Paths are never taken from the payload. All integers are little-endian.
use super::{packages::ARCHIVES, *};
use std::io::{BufWriter, Seek, SeekFrom};
const MAGIC: &[u8; 8] = b"VVOICE01";
const BLOCK: usize = 4096;
const BUFFER: usize = 2 * 1024 * 1024;
const END: u64 = u64::MAX;

fn read<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b).context("Неполный VVP")?;
    Ok(b)
}

pub(super) fn encode(
    original: &Path,
    verified: &Path,
    archive: &str,
    exe: &str,
    out: &Path,
    progress: &impl Fn(&str),
) -> Result<()> {
    let index = ARCHIVES
        .iter()
        .position(|v| *v == archive)
        .context("Неизвестный архив")?;
    let mut src = File::open(original)?;
    let mut dst = File::open(verified)?;
    let size = src.metadata()?.len();
    ensure!(
        size >= 64 && size == dst.metadata()?.len(),
        "Несовместимые размеры архивов"
    );
    let mut patch = BufWriter::new(File::create_new(out)?);
    patch.write_all(MAGIC)?;
    patch.write_all(&[index as u8])?;
    patch.write_all(&size.to_le_bytes())?;
    patch.write_all(blake3::Hash::from_hex(exe)?.as_bytes())?;
    let pos = patch.stream_position()?;
    patch.write_all(&[0; 64])?;
    let (mut h1, mut h2) = (blake3::Hasher::new(), blake3::Hasher::new());
    let mut a = vec![0; BUFFER];
    let mut b = vec![0; BUFFER];
    let mut offset = 0u64;
    while offset < size {
        let n = (size - offset).min(BUFFER as u64) as usize;
        src.read_exact(&mut a[..n])?;
        dst.read_exact(&mut b[..n])?;
        if offset == 0 {
            ensure!(
                &a[..4] == b"9FPR" && a[..64] == b[..64],
                "Не совпадает заголовок RPF9"
            )
        }
        h1.update(&a[..n]);
        h2.update(&b[..n]);
        if a[..n] != b[..n] {
            for (i, (x, y)) in a[..n]
                .chunks(BLOCK)
                .zip(b[..n].chunks_mut(BLOCK))
                .enumerate()
            {
                if x == y {
                    continue;
                }
                let first = x.iter().zip(y.iter()).position(|(s, t)| s != t).unwrap();
                let last = x.iter().zip(y.iter()).rposition(|(s, t)| s != t).unwrap() + 1;
                for k in first..last {
                    y[k] ^= x[k]
                }
                patch.write_all(&(offset + (i * BLOCK + first) as u64).to_le_bytes())?;
                patch.write_all(&((last - first) as u32).to_le_bytes())?;
                patch.write_all(&y[first..last])?;
            }
        }
        offset += n as u64;
        if offset.is_multiple_of(1 << 30) {
            progress(&format!("Сравнение RPF · {}%", offset * 100 / size))
        }
    }
    let (old, new) = (h1.finalize(), h2.finalize());
    ensure!(old != new, "В пакете нет изменений");
    patch.write_all(&END.to_le_bytes())?;
    patch.seek(SeekFrom::Start(pos))?;
    patch.write_all(old.as_bytes())?;
    patch.write_all(new.as_bytes())?;
    patch.flush()?;
    Ok(())
}

pub fn restore(
    patch: &Path,
    game: &Path,
    format: Format,
    out: &Path,
    progress: impl Fn(&str),
) -> Result<PathBuf> {
    ensure!(
        format != Format::Portable,
        "Выбери victory, overlay, vise или game"
    );
    let mut input = BufReader::new(File::open(patch)?);
    ensure!(&read::<8>(&mut input)? == MAGIC, "Нужен пакет VVP1");
    let archive = *ARCHIVES
        .get(read::<1>(&mut input)?[0] as usize)
        .context("Неизвестный архив")?;
    let len = u64::from_le_bytes(read(&mut input)?);
    let digest = blake3::Hash::from_bytes(read(&mut input)?);
    let original = blake3::Hash::from_bytes(read(&mut input)?);
    let patched = blake3::Hash::from_bytes(read(&mut input)?);
    ensure!(original != patched && len >= 64, "Пустой пакет");
    ensure!(
        hash(&game.join("game_scarlett_master.exe"))? == digest,
        "Нужна другая версия игры"
    );
    let mut source = File::open(game.join(archive))?;
    ensure!(
        len == source.metadata()?.len(),
        "Размер исходного RPF не совпадает"
    );
    let work = workspace(game, out)?;
    free(&work, len.saturating_add(128 * 1024 * 1024))?;
    let temp = tempfile::tempdir_in(&work)?;
    let path = temp.path().join("archive.rpf");
    let mut dest = File::create_new(&path)?;
    let (mut h1, mut h2) = (blake3::Hasher::new(), blake3::Hasher::new());
    let mut buf = vec![0; BUFFER];
    let mut change = [0; BLOCK];
    let mut next = u64::from_le_bytes(read(&mut input)?);
    let mut offset = 0u64;
    while offset < len {
        let n = (len - offset).min(BUFFER as u64) as usize;
        source.read_exact(&mut buf[..n])?;
        if offset == 0 {
            ensure!(&buf[..4] == b"9FPR", "Ожидается RPF9")
        }
        h1.update(&buf[..n]);
        while next < offset + n as u64 {
            let count = u32::from_le_bytes(read(&mut input)?) as usize;
            ensure!(
                next >= 64 && next >= offset && (1..=BLOCK).contains(&count),
                "Неверный диапазон изменений"
            );
            let start = (next - offset) as usize;
            ensure!(
                start + count <= n && start % BLOCK + count <= BLOCK,
                "Изменение выходит за границы блока"
            );
            input.read_exact(&mut change[..count])?;
            for i in 0..count {
                buf[start + i] ^= change[i]
            }
            let after = u64::from_le_bytes(read(&mut input)?);
            ensure!(after >= next + count as u64, "Пересечение изменений");
            next = after;
        }
        h2.update(&buf[..n]);
        dest.write_all(&buf[..n])?;
        offset += n as u64;
        if offset.is_multiple_of(1 << 30) {
            progress(&format!("Сборка RPF · {}%", offset * 100 / len))
        }
    }
    ensure!(
        next == END && input.read(&mut [0u8])? == 0,
        "Лишние данные в VVP"
    );
    ensure!(
        h1.finalize() == original,
        "Исходный RPF отличается. Нужен чистый архив той же сборки"
    );
    ensure!(
        h2.finalize() == patched,
        "Контрольная сумма результата не совпала"
    );
    dest.sync_all()?;
    drop(dest);
    progress("Сверка записанного архива");
    ensure!(hash(&path)? == patched, "Ошибка повторного чтения файла");
    packages::publish(
        &work,
        archive,
        digest.to_hex().as_str(),
        format,
        game,
        &path,
        &progress,
    )
}
