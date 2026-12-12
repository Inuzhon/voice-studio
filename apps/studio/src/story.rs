//! Editorial order. A mission number is a replay index, never a playback timestamp.
use crate::catalog::Line;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Place {
    pub chapter: u8,
    pub number: u16,
    pub group: &'static str,
    pub inferred: bool,
    pub scene: &'static str,
    #[serde(skip)]
    phase: u16,
}
#[derive(Serialize)]
pub struct Group {
    #[serde(flatten)]
    place: Place,
    total: usize,
    single: usize,
}
pub struct Index {
    pub order: Vec<usize>,
    pub groups: Vec<Group>,
    pub mapped: usize,
    pub direct: usize,
}
fn groups() -> Result<HashMap<&'static str, Place>> {
    let mut map = HashMap::new();
    for line in include_str!("story/missions.txt")
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let mut fields = line.split_whitespace();
        let chapter = fields.next().context("Нет главы")?.parse()?;
        let number = fields.next().context("Нет номера")?.parse()?;
        ensure!(
            (1..=5).contains(&chapter) && number > 0,
            "Ошибка карты глав"
        );
        for name in fields {
            let group = name.trim_start_matches('~');
            let place = Place {
                chapter,
                number,
                group,
                inferred: name.starts_with('~'),
                scene: "",
                phase: 0,
            };
            ensure!(map.insert(group, place).is_none(), "Повтор группы {group}");
        }
    }
    Ok(map)
}
fn prologue(key: &str) -> (u16, &'static str) {
    // Prefixes describe branches and alternatives as well as mandatory dialogue.
    // Order inside a branch comes from the numeric parts of the subtitle label.
    const STAGES: &[(&str, &[&str])] = &[
        (
            "У окна",
            &["INT_LEADOUT_STRE", "INT_LEADOUT", "IG2_PR_CALLOUT"],
        ),
        (
            "У двери",
            &[
                "GKNOCKR",
                "GUARD_LETSGO",
                "INSPT",
                "CELLMATE",
                "C_EXIT",
                "GUARD_BANT",
                "GUARD_WAVES",
            ],
        ),
        (
            "Коридор",
            &[
                "FRST_HALL",
                "GUARD_MOVE",
                "GUARD_PUSH",
                "GUARD_ILO",
                "IG3_",
                "AFTER_IG3",
                "GRD_",
                "IG14_",
                "GUARD2_",
            ],
        ),
        (
            "Общая комната",
            &[
                "IG34_ENTER",
                "IG34_CALL",
                "IG34_STOPS",
                "DESK_",
                "OPENING_CHAT",
                "IG46_",
                "IG20_",
                "TVGIRL",
                "IG11_",
                "VENUS_",
                "IG25_",
                "IG26_",
                "IG35_",
                "IG36_",
                "BRAID_",
                "IG40_",
                "COMMON",
                "COM",
                "YOLANDA",
            ],
        ),
        (
            "К кабинету",
            &[
                "IG38_FINISH",
                "IG38_REGROUP_CO",
                "REGROUP",
                "IG38_REGROUP",
                "WNT_TO_OFFICE",
                "ABOUT_TIME",
                "IDLE_PRE_STEF",
            ],
        ),
        (
            "Приём",
            &[
                "S_CALL",
                "STEF_CALL",
                "LI_INTERVIEW",
                "STEF_",
                "TAKE_A_SEAT",
                "MCS2_",
            ],
        ),
        (
            "Ограбление",
            &[
                "LI_STICKUP",
                "IG22_BANKROB",
                "FILL_FAST",
                "IG22_CLERK",
                "THREATEN",
                "IG22_",
                "SCAMMER",
                "TELLER",
                "CIV_",
                "CPL",
                "LADY",
                "HERO",
                "TLR",
                "MECHANIC",
                "IG21_",
            ],
        ),
        (
            "Побег",
            &[
                "DYE_",
                "ES_REACT",
                "SEECOP",
                "COP",
                "FOOT_COP",
                "CHASE_FOOT",
                "CARJACK",
                "VEH_CRASH",
                "P1",
                "TRY_RTRN",
                "CINE_COP",
                "LI_MCS4",
                "MCS4_",
                "MCS6_",
            ],
        ),
        ("Финал сцены", &["EXT_"]),
    ];
    for (i, (title, patterns)) in STAGES.iter().enumerate() {
        if let Some(j) = patterns.iter().position(|p| key.starts_with(p)) {
            return ((i * 32 + j) as u16, title);
        }
    }
    (999, "Прочие варианты")
}
fn stage(group: &str, key: &str) -> (u16, &'static str) {
    if group == "INT_PROLO" {
        return prologue(key);
    }
    let prefix = key.split('_').next().unwrap_or_default();
    if prefix == "INT" {
        (0, "Вступление")
    } else if prefix == "EXT" {
        (900, "Завершение")
    } else if let Some(num) = prefix
        .strip_prefix("MCS")
        .and_then(|s| s.parse::<u16>().ok())
    {
        (num.clamp(1, 798), "Кат-сцена")
    } else if prefix.starts_with("IG") && prefix.as_bytes().get(2).is_some_and(u8::is_ascii_digit) {
        (500, "Игровая сцена")
    } else {
        (800, "Диалоги и варианты")
    }
}
fn natural(label: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(label.len() + 4);
    for part in label
        .as_bytes()
        .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
    {
        if part[0].is_ascii_digit() {
            let start = part
                .iter()
                .position(|&b| b != b'0')
                .unwrap_or(part.len() - 1);
            let digits = &part[start..];
            key.push(b'0');
            key.extend_from_slice(&(digits.len() as u32).to_be_bytes());
            key.extend_from_slice(digits);
        } else {
            key.extend_from_slice(part)
        }
    }
    key
}
impl Index {
    pub fn build(rows: &mut [Line]) -> Result<Self> {
        let map = groups()?;
        let mut stats = BTreeMap::new();
        let mut mapped = 0;
        let mut direct = 0;
        for row in rows.iter_mut() {
            let Some((group, _)) = row.wave.split_once("AU_") else {
                continue;
            };
            let Some(mut place) = map.get(group).copied() else {
                continue;
            };
            let key = row
                .label
                .strip_prefix(group)
                .and_then(|s| s.strip_prefix('_'))
                .unwrap_or(&row.label);
            let stats = stats
                .entry((place.chapter, place.number, place.group))
                .or_insert(Group {
                    place,
                    total: 0,
                    single: 0,
                });
            stats.total += 1;
            stats.single += usize::from(row.status == "single");
            mapped += 1;
            direct += usize::from(!place.inferred);
            (place.phase, place.scene) = stage(group, key);
            row.story = Some(place);
        }
        let mut order = (0..rows.len()).collect::<Vec<_>>();
        order.sort_by_cached_key(|&i| {
            let row = &rows[i];
            if let Some(p) = row.story {
                (p.chapter, p.number, p.group, p.phase, natural(&row.label))
            } else {
                (u8::MAX, u16::MAX, "", 0, vec![])
            }
        });
        Ok(Self {
            order,
            groups: stats.into_values().collect(),
            mapped,
            direct,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn story_keeps_catalog_ids_and_groups_variants() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tsv = dir.path().join("voices.tsv");
        let mut contents = String::from(
            "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
        );
        for (i, (group, label)) in [
            ("AFT_INT_AIR", "CALL_1"),
            ("INT_CHASE", "INT_1"),
            ("INT_PROLO", "MCS2_11"),
            ("INT_PROLO", "MCS2_2"),
            ("INT_PROLO", "INT_LEADOUT_STRE_1"),
            ("COM_KBOS_CC", "CALL_2"),
        ]
        .into_iter()
        .enumerate()
        {
            contents.push_str(&format!("single\t{group}AU_{i}\t00000001\t{group}_{label}\t\tТест\tTest\tstory\tbank\ta.awc\tselector\t1\tOpus-mono\t960\n"));
        }
        std::fs::write(&tsv, contents)?;
        let catalog = crate::catalog::Catalog::load(&tsv)?;
        assert_eq!(catalog.story.order, [4, 3, 2, 1, 5, 0]);
        assert_eq!(catalog.story.direct, 4);
        assert_eq!(catalog.story.groups[0].single, 3);
        assert!(catalog.get(&catalog.rows[0].id)?.story.is_none());
        Ok(())
    }
    #[test]
    fn opening_precedes_the_flashback() {
        assert!(prologue("INT_LEADOUT_STRE_1").0 < prologue("INT_LEADOUT_1").0);
        assert!(prologue("LI_INTERVIEW_1").0 < prologue("LI_STICKUP_1").0);
        assert!(natural("IG3_B10_2") < natural("IG3_B10_11"));
        assert!(natural("IG3_B10_11") < natural("IG12_B2_1"));
    }
    #[test]
    fn mission_ids_are_not_chapter_boundaries() -> Result<()> {
        let map = groups()?;
        assert_eq!(map["INT_PROLO"].chapter, 1);
        assert_eq!(map["CSC_TRH_CHART"].chapter, 1);
        assert_eq!(map["SFH_TAXI"].chapter, 5);
        assert_eq!(map["MNY_CAR"].chapter, 4);
        assert!(map["COM_KBOS_CC"].inferred);
        assert!(!map.contains_key("AFT_INT_AIR"));
        Ok(())
    }
}
