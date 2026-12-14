//! The hash identifies the *name of a template*. Validate the transformation
//! from the slot grammar to the expanded file, then count the English lines.
//! Do not depend on them having the same order as the audio streams.
use super::*;
use serde::Serialize;

const LINE_HEADER: &str = "hash\tvariant\tname\ttext";
const SOURCES: [(&str, &str); 2] = [("scanner", "central"), ("dispatch", "heli")];
// Four bits per bank, one per overlapping population.
const SCOPES: [&str; 4] = ["expanded", "sentences", "lines", "reports"];

#[derive(Default, Serialize, Clone, Copy)]
struct Volume {
    count: usize,
    letters: usize,
    digits: usize,
    characters: usize,
}
impl Volume {
    fn add(&mut self, s: &str) {
        self.count += 1;
        for c in s.chars() {
            self.characters += 1;
            self.letters += usize::from(c.is_alphabetic());
            self.digits += usize::from(c.is_ascii_digit());
        }
    }
}

#[derive(Default)]
struct Sentences {
    exact: HashMap<Box<str>, u8>,
    counts: [Volume; 8],
}
impl Sentences {
    fn add(&mut self, text: &str, flags: u8) {
        for (i, count) in self.counts.iter_mut().enumerate() {
            if flags & (1 << i) != 0 {
                count.add(text);
            }
        }
        if let Some(f) = self.exact.get_mut(text) {
            *f |= flags;
        } else {
            self.exact.insert(text.into(), flags);
        }
    }
    fn finish(self) -> Value {
        let mut exact = [Volume::default(); 8];
        let mut folded = HashMap::<Box<str>, u8>::with_capacity(self.exact.len());
        let mut unions = [Volume::default(); 4];
        let mut lines_only = [0usize; 2];
        let mut outside = [0usize; 2];
        for (text, flags) in self.exact {
            for i in 0..2 {
                let b = flags >> (4 * i);
                if b & 4 != 0 && b & 1 == 0 {
                    lines_only[i] += 1;
                }
                if b & 1 != 0 && b & 2 == 0 {
                    outside[i] += 1;
                }
            }
            for (i, total) in exact.iter_mut().enumerate() {
                if flags & (1 << i) != 0 {
                    total.add(&text);
                }
            }
            for (i, total) in unions.iter_mut().enumerate() {
                if (flags | (flags >> 4)) & (1 << i) != 0 {
                    total.add(&text);
                }
            }
            // Never strip punctuation, numbers or words to infer equivalence.
            let normalized = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            *folded.entry(normalized.into_boxed_str()).or_default() |= flags;
        }
        let mut normal = [Volume::default(); 8];
        let mut normal_unions = [Volume::default(); 4];
        let mut nonempty = [0usize; 8];
        for (text, flags) in folded {
            for (i, n) in normal.iter_mut().enumerate() {
                if flags & (1 << i) != 0 {
                    n.add(&text);
                    if text.chars().any(char::is_alphanumeric) {
                        nonempty[i] += 1;
                    }
                }
            }
            for (i, n) in normal_unions.iter_mut().enumerate() {
                if (flags | (flags >> 4)) & (1 << i) != 0 {
                    n.add(&text);
                }
            }
        }
        let mut summary = json!({});
        for (i, (_, group)) in SOURCES.iter().enumerate() {
            for (scope, key) in SCOPES.iter().enumerate() {
                let j = 4 * i + scope;
                let total = self.counts[j];
                summary[group][key] = json!({"total":total,"unique":exact[j],
                    "extra_copies":total.count-exact[j].count,"case_whitespace_folded":normal[j],
                    "folded_with_letters_or_digits":nonempty[j]});
            }
            summary[group]["lines_missing_from_expanded_exact"] = json!(lines_only[i]);
            summary[group]["distinct_expanded_outside_sentences"] = json!(outside[i]);
        }
        for (i, key) in SCOPES.iter().enumerate() {
            summary["combined"][key] = json!({"unique_english":unions[i],
                "shared_english":exact[i].count+exact[i+4].count-unions[i].count,
                "unique_ignoring_case_and_whitespace":normal_unions[i],
                "role_specific_clips":exact[i].count+exact[i+4].count,
                "role_specific_characters":exact[i].characters+exact[i+4].characters,
                "role_specific_letters":exact[i].letters+exact[i+4].letters});
        }
        summary
    }
}

#[derive(Debug)]
enum Item {
    Literal(String),
    Slot(String),
}
fn parse(pattern: &str) -> Result<Vec<Item>> {
    let mut parts = vec![];
    let mut tail = pattern;
    while let Some((a, b)) = tail.split_once('{') {
        ensure!(!a.contains('}'));
        if !a.is_empty() {
            parts.push(Item::Literal(a.into()));
        }
        let (key, rest) = b.split_once('}').context("Unclosed slot")?;
        ensure!(!key.is_empty() && !key.contains('{'));
        parts.push(Item::Slot(key.to_lowercase()));
        tail = rest;
    }
    ensure!(!tail.contains('}'));
    if !tail.is_empty() {
        parts.push(Item::Literal(tail.into()));
    }
    Ok(parts)
}

struct Pattern {
    name: String,
    hash: u32,
    ordinal: usize,
    parts: Vec<Item>,
}
type Options = HashMap<String, Vec<String>>;

#[derive(Default)]
struct Grammar {
    roots: Vec<Pattern>,
    fragments: HashMap<String, Vec<Vec<Item>>>,
    aliases: HashMap<String, String>,
    events: HashMap<String, (u32, usize, usize)>,
    reports: HashSet<u32>,
}
impl Grammar {
    fn load(dir: &Path, source: &str, group: &str) -> Result<Self> {
        let mut g = Self::default();
        // Validate the two joins in these specific XML exports independently.
        // Reject new layouts instead of interpreting them as empty mappings.
        let xml = fs::read_to_string(dir.join(format!("{source}.xml")))?;
        let block = xml
            .split_once("<Sentences>")
            .and_then(|(_, s)| s.split_once("</Sentences>"))
            .context("Missing Sentences list")?
            .0;
        let mut names = HashSet::new();
        for row in block.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let name = row
                .strip_prefix("<Item>")
                .and_then(|s| s.strip_suffix("</Item>"))
                .context("Unexpected sentence export")?;
            ensure!(names.insert(name), "Duplicate XML entry {name}");
        }
        let xml = fs::read_to_string(dir.join("reports.xml"))?;
        let re = regex::Regex::new(
            r"<Key>(hash_\w+)</Key>\s*<Value>\s*<SentenceHash>(hash_\w+)</SentenceHash>",
        )?;
        let mut references = HashMap::<u32, Vec<u32>>::new();
        for items in re.captures_iter(&xml) {
            references
                .entry(hex(&items[2])?)
                .or_default()
                .push(hex(&items[1])?);
        }
        ensure!(
            references.values().map(Vec::len).sum::<usize>()
                == xml.matches("<SentenceHash>").count()
        );
        for row in tsv(
            &dir.join("events.tsv"),
            "bank\tname\thash\treportHashes\tvariants\texpansions",
        )?
        .lines()
        {
            let row = row?;
            let [bank, name, hash, reports, count, n] = fields(&row)?;
            if bank != group {
                continue;
            }
            let h = hex(hash)?;
            ensure!(
                names.remove(name) && joaat(0, name) == h,
                "Unexpected event or hash for {name}"
            );
            let links = reports
                .split(',')
                .filter(|s| !s.is_empty())
                .map(hex)
                .collect::<Result<Vec<_>>>()?;
            ensure!(
                references.get(&h).map(Vec::as_slice).unwrap_or_default() == links,
                "Unexpected report links for {name}"
            );
            if !links.is_empty() {
                g.reports.insert(h);
            }
            ensure!(
                g.events
                    .insert(name.to_lowercase(), (h, count.parse()?, n.parse()?))
                    .is_none()
            );
        }
        ensure!(names.is_empty(), "Unlinked sentences in XML");
        for row in tsv(
            &dir.join("aliases.tsv"),
            "source\tfrom\tto\toptional\tordinal\toptionalName",
        )?
        .lines()
        {
            let row = row?;
            let [family, from, to, optional, _, _] = fields(&row)?;
            if family != source {
                continue;
            }
            ensure!(
                optional == "false",
                "Re-evaluate optional grammar for {from}"
            );
            ensure!(
                g.aliases
                    .insert(from.to_lowercase(), to.to_lowercase())
                    .is_none()
            );
        }
        for row in tsv(
            &dir.join("templates.tsv"),
            "source\tsentenceHash\treports\tfragment\tname\tvariant\tkey\tpattern",
        )?
        .lines()
        {
            let row = row?;
            let [family, hash, _, fragment, name, ordinal, _, pattern] = fields(&row)?;
            if family != source {
                continue;
            }
            let hash = hex(hash)?;
            ensure!(
                joaat(0, name) == hash,
                "Unexpected template hash for {name}"
            );
            let parts = parse(pattern)?;
            match fragment {
                "1" => g
                    .fragments
                    .entry(name.to_lowercase())
                    .or_default()
                    .push(parts),
                "0" => g.roots.push(Pattern {
                    name: name.to_string(),
                    hash,
                    ordinal: ordinal.parse()?,
                    parts,
                }),
                _ => bail!("Unknown fragment flag"),
            }
        }
        ensure!(!g.roots.is_empty() && !g.events.is_empty());
        Ok(g)
    }
    fn rows<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Vec<Item>> {
        let label = self.aliases.get(key).map_or(key, String::as_str);
        // A label can also serve as a slot even when its fragment flag is
        // false (for instance the nested scanner label "at location").
        self.fragments.get(label).into_iter().flatten().chain(
            self.roots
                .iter()
                .filter(move |p| p.name.eq_ignore_ascii_case(label))
                .map(|p| &p.parts),
        )
    }
    fn resolve(&self, key: &str, out: &mut Options, path: &mut Vec<String>) -> Result<()> {
        if out.contains_key(key) {
            return Ok(());
        }
        ensure!(
            path.len() < 16 && !path.iter().any(|k| k == key),
            "Grammar cycle at {key}"
        );
        path.push(key.into());
        let mut values = vec![];
        for parts in self.rows(key) {
            let mut list = vec![String::new()];
            for item in parts {
                match item {
                    Item::Literal(s) => {
                        for text in &mut list {
                            text.push_str(s);
                        }
                    }
                    Item::Slot(name) => {
                        self.resolve(name, out, path)?;
                        let choices = &out[name];
                        ensure!(list.len().saturating_mul(choices.len()) <= 1_000_000);
                        list = list
                            .iter()
                            .flat_map(|s| choices.iter().map(move |end| format!("{s}{end}")))
                            .collect();
                    }
                }
            }
            values.extend(list);
        }
        ensure!(!values.is_empty(), "Unknown or empty slot {key}");
        out.insert(key.into(), values);
        path.pop();
        Ok(())
    }
}

#[derive(Default)]
struct Pieces {
    clips: BTreeMap<String, (usize, usize)>,
    slot_names: HashSet<String>,
    plain: Volume,
    root_templates: usize,
    expanded: usize,
}
impl Pieces {
    fn record(
        &mut self,
        pattern: &Pattern,
        choices: &Options,
        combinations: usize,
        nested: Option<&Grammar>,
    ) {
        if combinations == 0 {
            return;
        }
        self.root_templates += 1;
        self.expanded += combinations;
        if let [Item::Literal(s)] = pattern.parts.as_slice() {
            self.plain.add(s);
        }
        self.add(&pattern.parts, choices, combinations, nested, false);
    }
    fn add(
        &mut self,
        parts: &[Item],
        choices: &Options,
        combinations: usize,
        nested: Option<&Grammar>,
        in_slot: bool,
    ) {
        for p in parts {
            match p {
                Item::Literal(text) => {
                    if let Some(s) = spoken(text) {
                        let uses = self.clips.entry(s).or_default();
                        if in_slot {
                            uses.1 += combinations;
                        } else {
                            uses.0 += combinations;
                        }
                    }
                }
                Item::Slot(key) => {
                    self.slot_names.insert(key.clone());
                    let freq = combinations / choices[key].len();
                    if let Some(grammar) = nested {
                        // The normal estimate keeps each replacement intact. For
                        // the lower bound follow nested replacements down to
                        // their literals, preserving each branch's multiplicity.
                        for row in grammar.rows(key) {
                            let n = row
                                .iter()
                                .map(|p| match p {
                                    Item::Literal(_) => 1,
                                    Item::Slot(name) => choices[name].len(),
                                })
                                .product::<usize>();
                            self.add(row, choices, n * freq, nested, true);
                        }
                    } else {
                        for text in &choices[key] {
                            if let Some(s) = spoken(text) {
                                self.clips.entry(s).or_default().1 += freq;
                            }
                        }
                    }
                }
            }
        }
    }
    fn summarize(&self, group: &str, scope: &str, out: &mut String) -> Result<Value> {
        use std::fmt::Write as _;
        let mut literal = Volume::default();
        let mut slots = Volume::default();
        let mut unique = Volume::default();
        let mut segments = 0;
        let mut letters = 0;
        for (text, &(a, b)) in &self.clips {
            if a > 0 {
                literal.add(text)
            }
            if b > 0 {
                slots.add(text)
            }
            unique.add(text);
            segments += a + b;
            letters += (a + b) * text.chars().filter(|c| c.is_alphabetic()).count();
            writeln!(out, "{group}\t{scope}\t{a}\t{b}\t{text}")?;
        }
        Ok(
            json!({"template_variants":self.root_templates,"expansions":self.expanded,
            "slot_names":self.slot_names.len(),"literal_only_templates":self.plain,
            "unique_static":literal,"unique_slot_values":slots,"unique_combined":unique,
            "overlap_static_and_slot":literal.count+slots.count-unique.count,
            "occurrences":segments,"letters_with_repeats":letters}),
        )
    }
}
fn spoken(raw: &str) -> Option<String> {
    let s = raw.trim();
    s.chars().any(char::is_alphanumeric).then(|| s.to_string())
}

fn expand(
    parts: &[Item],
    slots: &Options,
    text: &mut String,
    f: &mut impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let Some((first, rest)) = parts.split_first() else {
        return f(text);
    };
    let start = text.len();
    match first {
        Item::Literal(s) => {
            text.push_str(s);
            expand(rest, slots, text, f)?;
            text.truncate(start);
        }
        Item::Slot(key) => {
            for s in &slots[key] {
                text.push_str(s);
                expand(rest, slots, text, f)?;
                text.truncate(start);
            }
        }
    }
    Ok(())
}

pub(super) fn measure(dir: &Path) -> Result<(Value, String, String)> {
    let mut lines = Sentences::default();
    let mut report = json!({});
    let mut tsv_out = "group\tscope\tliteral_uses\tslot_uses\ten\n".to_string();
    let mut additional = tsv_out.clone();
    for (i, (source, group)) in SOURCES.into_iter().enumerate() {
        let g = Grammar::load(dir, source, group)?;
        let mut choices = HashMap::new();
        let mut all = Pieces::default();
        let mut active = Pieces::default();
        let mut linked = Pieces::default();
        let mut recursive = Pieces::default();
        let mut record = String::new();
        let mut checked = tsv(&dir.join(format!("{source}-expanded.tsv")), LINE_HEADER)?;
        let mut counts = BTreeMap::<String, (usize, usize)>::new();
        let mut hashes = HashMap::new();
        for p in &g.roots {
            let key = p.name.to_lowercase();
            let event = g.events.contains_key(&key);
            let report = g.reports.contains(&p.hash);
            ensure!(!report || event);
            if let Some(old) = hashes.insert(p.hash, &p.name) {
                ensure!(old == &p.name, "Ambiguous label {} vs {}", p.name, old);
            }
            for item in &p.parts {
                if let Item::Slot(name) = item {
                    g.resolve(name, &mut choices, &mut vec![])?;
                }
            }
            let mut n = 0;
            expand(&p.parts, &choices, &mut String::new(), &mut |text| {
                record.clear();
                ensure!(
                    checked.read_line(&mut record)? > 0,
                    "Expanded file ends early"
                );
                let [h, v, name, verified] = fields(&record)?;
                ensure!(
                    hex(h)? == p.hash
                        && v.parse::<usize>()? == p.ordinal
                        && name == p.name
                        && text == verified,
                    "Expansion mismatch {group} / {} / {} / {n}",
                    p.name,
                    p.ordinal
                );
                n += 1;
                lines.add(
                    text,
                    (if report {
                        11
                    } else if event {
                        3
                    } else {
                        1
                    }) << (4 * i),
                );
                Ok(())
            })?;
            let entry = counts.entry(key).or_default();
            entry.0 += 1;
            entry.1 += n;
            all.record(p, &choices, n, None);
            if event {
                active.record(p, &choices, n, None);
                recursive.record(p, &choices, n, Some(&g));
            }
            if report {
                linked.record(p, &choices, n, None);
            }
        }
        ensure!(
            checked.read_line(&mut record)? == 0,
            "Unexpected extra expansions"
        );
        for (name, &(_, variants, total)) in &g.events {
            ensure!(
                counts.get(name) == Some(&(variants, total)),
                "Event {name} has unexpected totals"
            );
        }
        let mut archive = tsv(&dir.join(format!("{source}-lines.tsv")), LINE_HEADER)?;
        let mut unmatched = 0;
        loop {
            record.clear();
            if archive.read_line(&mut record)? == 0 {
                break;
            }
            let [h, _, name, text] = fields(&record)?;
            if hashes.get(&hex(h)?).is_none_or(|&known| known != name) {
                unmatched += 1;
            }
            lines.add(text, 4 << (4 * i));
        }
        report[group] = json!({"label_hashes":hashes.len(),"registered_events":g.events.len(),
            "fragment_names":g.fragments.len(),"fragment_variants":g.fragments.values().map(Vec::len).sum::<usize>(),
            "unmatched_name_in_lines":unmatched,
            "events_with_report_reference":g.reports.len(),
            "linked_parts":linked.summarize(group,"reports",&mut additional)?,
            "nested_parts":recursive.summarize(group,"recursive_sentences",&mut additional)?,
            "all_parts":all.summarize(group,"expanded",&mut tsv_out)?,
            "active_parts":active.summarize(group,"sentences",&mut tsv_out)?});
    }
    report["sentences"] = lines.finish();
    for (_, group) in SOURCES {
        for (full, parts) in [
            ("expanded", "all_parts"),
            ("sentences", "active_parts"),
            ("reports", "linked_parts"),
            ("sentences", "nested_parts"),
        ] {
            ensure!(
                report[group][parts]["letters_with_repeats"]
                    == report["sentences"][group][full]["total"]["letters"]
            );
        }
    }
    Ok((report, tsv_out, additional))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_replacements_preserve_every_occurrence() -> Result<()> {
        let mut g = Grammar::default();
        g.fragments
            .insert("places".into(), vec![parse("A")?, parse("B")?]);
        g.aliases.insert("place".into(), "places".into());
        g.fragments
            .insert("area".into(), vec![parse("at {Place}")?, parse("below")?]);
        let p = Pattern {
            name: "test".into(),
            hash: 0,
            ordinal: 0,
            parts: parse("Unit {place}, {area}.")?,
        };
        let mut choices = Options::new();
        g.resolve("area", &mut choices, &mut vec![])?;
        let mut lines = vec![];
        expand(&p.parts, &choices, &mut String::new(), &mut |text| {
            lines.push(text.to_string());
            Ok(())
        })?;
        assert_eq!(
            lines,
            [
                "Unit A, at A.",
                "Unit A, at B.",
                "Unit A, below.",
                "Unit B, at A.",
                "Unit B, at B.",
                "Unit B, below."
            ]
        );
        let mut flat = Pieces::default();
        let mut nested = Pieces::default();
        flat.record(&p, &choices, lines.len(), None);
        nested.record(&p, &choices, lines.len(), Some(&g));
        assert_eq!(flat.clips["A"], (0, 3));
        assert_eq!(flat.clips["at B"], (0, 2));
        assert_eq!(nested.clips["at"], (0, 4));
        assert_eq!(nested.clips["A"], (0, 5));
        assert_eq!(nested.clips["Unit"], (6, 0));
        assert!(!nested.clips.contains_key("."));
        Ok(())
    }
    #[test]
    fn unknown_cyclic_or_damaged_slots_are_rejected() -> Result<()> {
        let mut g = Grammar::default();
        g.fragments.insert("a".into(), vec![parse("{b}")?]);
        assert!(g.resolve("a", &mut Options::new(), &mut vec![]).is_err());
        g.fragments.insert("b".into(), vec![parse("{a}")?]);
        assert!(g.resolve("a", &mut Options::new(), &mut vec![]).is_err());
        for pattern in ["{missing", "stray }", "{{nested}}", "{}"] {
            assert!(parse(pattern).is_err());
        }
        Ok(())
    }
    #[test]
    fn equality_does_not_discard_numbers_punctuation_or_roles() {
        let mut lines = Sentences::default();
        for text in ["Car 1!", "car 1!", "Car 2!", "Car 2.", "Car 2."] {
            lines.add(text, 11);
        }
        lines.add("Car 1!", 11 << 4);
        let s = lines.finish();
        assert_eq!(s["central"]["sentences"]["extra_copies"], 1);
        assert_eq!(s["central"]["reports"]["unique"]["count"], 4);
        assert_eq!(s["combined"]["sentences"]["shared_english"], 1);
        assert_eq!(s["combined"]["sentences"]["role_specific_clips"], 5);
        assert_eq!(
            s["combined"]["sentences"]["unique_ignoring_case_and_whitespace"]["count"],
            3
        );
        assert_eq!(s["combined"]["lines"]["unique_english"]["count"], 0);
    }
}
