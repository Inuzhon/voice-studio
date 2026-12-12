//! Check dialogue against the actual game strings, not the synthesis prompt.
use super::*;
use std::collections::HashMap;

fn key(label: &str) -> u32 {
    let mut h = 0u32;
    for b in label.bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

fn strings(data: &[u8]) -> Result<HashMap<u32, &str>> {
    ensure!(data.starts_with(b"2TXG") && data.len() >= 8);
    let word = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let n = word(4) as usize;
    ensure!(n <= (data.len() - 8) / 8);
    let mut map = HashMap::new();
    for i in 0..n {
        let p = word(12 + 8 * i) as usize;
        ensure!(p >= 8 + 8 * n && p < data.len());
        let end = data[p..]
            .iter()
            .position(|&b| b == 0)
            .context("Строка без окончания")?;
        ensure!(
            map.insert(word(8 + 8 * i), std::str::from_utf8(&data[p..p + end])?)
                .is_none()
        );
    }
    Ok(map)
}

fn words(text: &str) -> Vec<String> {
    let mut out = String::new();
    let mut end = None;
    for c in text.chars() {
        if end == Some(c) {
            end = None;
            out.push(' ');
        } else if end.is_none() {
            match c {
                '~' => end = Some('~'),
                '[' => end = Some(']'),
                _ => out.push(c),
            }
        }
    }
    out.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn read(root: &Path, name: &str) -> Result<String> {
    ensure!(!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    let raw = bounded(&root.join("revision").join(format!("{name}.tsv")), 4 << 20)?;
    Ok(String::from_utf8(raw)?)
}

pub(super) fn lines(sheet: &str) -> Result<String> {
    let mut lines = String::new();
    for row in sheet.lines().filter(|s| !s.is_empty()) {
        let p: Vec<_> = row.split('\t').collect();
        ensure!(p.len() == 7 && !p[5].is_empty(), "Неверная запись плана");
        lines.push_str(&format!(
            "{} {} {}\n",
            p[..4].join(" "),
            p[4].replace(' ', "_"),
            p[6]
        ));
    }
    Ok(lines)
}

pub(super) fn check(st: &Studio, root: &Path, name: &str) -> Result<()> {
    let sheet = read(root, name)?;
    validate(st, root, name, &sheet)
}

pub(super) fn validate(st: &Studio, root: &Path, name: &str, sheet: &str) -> Result<()> {
    let cues = parse(&lines(sheet)?)?;
    let data = bounded(&st.config.root.join("story-order/ru.txt"), 32 << 20)?;
    let table = strings(&data)?;
    let catalogue: HashMap<_, _> = st
        .catalog
        .rows
        .iter()
        .filter(|l| !l.ru.is_empty() && l.label.starts_with("FBK_STRY000_"))
        .map(|l| (l.label.as_str(), l.ru.as_str()))
        .collect();
    let mut report = Vec::new();
    let mut issues = 0;
    let mut coverage: BTreeMap<&str, Vec<bool>> = BTreeMap::new();
    for (row, c) in sheet.lines().filter(|s| !s.is_empty()).zip(cues) {
        let labels = row.split('\t').nth(5).unwrap();
        let standalone = hex(&c.bank, 24);
        let original = if standalone {
            let line = st.catalog.get(&c.bank)?;
            ensure!(line.label == labels && c.end == line.samples as usize / 48 && c.start == 0);
            line.ru.clone()
        } else {
            labels
                .split('+')
                .map(|s| table.get(&key(s)).or_else(|| catalogue.get(s)).copied())
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default()
                .join(" ")
        };
        let actual = words(&c.text);
        let source = words(&original);
        if !standalone
            && !actual.is_empty()
            && let Some(offset) = source
                .windows(actual.len())
                .position(|slice| slice == actual)
        {
            let mut cursor = 0;
            for label in labels.split('+') {
                let part = table
                    .get(&key(label))
                    .or_else(|| catalogue.get(label))
                    .context("Нет метки")?;
                let covered = coverage
                    .entry(label)
                    .or_insert_with(|| vec![false; words(part).len()]);
                for bit in covered.iter_mut() {
                    *bit |= (offset..offset + actual.len()).contains(&cursor);
                    cursor += 1;
                }
            }
        }
        let state = if actual.is_empty() || source.is_empty() {
            "unmapped"
        } else if actual == source {
            "exact"
        } else if !standalone && source.windows(actual.len()).any(|s| s == actual) {
            "part"
        } else {
            "different"
        };
        if matches!(state, "unmapped" | "different") {
            issues += 1;
            println!(
                "{state} {} {} {labels}: {} / {original}",
                c.bank, c.start, c.text
            );
        }
        report.push(json!({"label":labels,"bank":c.bank,"start":c.start,"text":c.text,"original":original,"state":state,"id":c.key()}));
    }
    for (label, bits) in coverage {
        if bits.contains(&false) {
            issues += 1;
            println!(
                "Неполная строка {label}: {} слов без дубля",
                bits.iter().filter(|v| !**v).count()
            );
        }
    }
    atomic(
        &root.join("revision").join(format!("{name}-check.json")),
        &serde_json::to_vec_pretty(&report)?,
        true,
    )?;
    println!(
        "{} строк сверено, {} требуют ручного решения",
        report.len(),
        issues
    );
    ensure!(issues == 0, "Есть расхождения с субтитрами");
    Ok(())
}

#[test]
fn check_markup_and_invalid_tables() {
    assert_eq!(
        words("~sl:0.1~~tone~[вздох]~tone~ Всё.~n~~m~Да!"),
        ["все", "да"]
    );
    assert!(strings(b"2TXG\x01\x00\x00\x00").is_err());
    assert!(strings(b"2TXG\x01\x00\x00\x00ABCDEFGH").is_err());
    assert_eq!(key("Cue_A"), key("cue_a"));
}
