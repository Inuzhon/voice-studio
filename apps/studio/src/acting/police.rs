//! Curated scene families. A mention of the police is not a speaker label.
use super::*;
use batch::Trial;
use regex::Regex;
use std::sync::LazyLock;
use voice_project::catalog::Line;
use voice_providers::{Tuning, eleven};

static RADIO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    "^(BIL_HOUSE_SCE2_GRP2_1|BIL_PRECI_MCS7|CLB_TOWER_SWAT_CHECK|CLB_TOWER_DL_(HELI_HIJACK|SWAT_BREACH|RAID3)|COA_RAID_PAYLOAD_COMBAT_COP2|CSC_DRT_MALL_HELI2|IE_CSTUN_V1_CUSTODY|IE_SRAID_TRESPS_HIGH_[GL]C|IE_SRAIG_SWLEAD_COMMS)_[0-9]+$|",
    "^(CMP_KSTSH_V1_PLYR_WANTED_2|IE_SRAIG_IG1_INVESTIGATE_9)$|",
    "^(AIR_CATER_STEAL_TRUCK|AIR_FINAL_CHSE_PLA_COPDISP|BIL_CONFR_(MENDEZ_(SCANNER[12]?(_LOST|_SPOTTED)?|SCN_NME[12])|DISP_(MISC|BRIDGE|STADIUM|STORAGE|TRASH)|LAW_INSPECT_DISP)",
    "|BIL_PICK_DL_SHOOTOUT_[12]|BIL_PRECI_MENDEZ_DISPATCH|CSC_SRS_BYBST_DISPATCH|IE_DUIT_DISPATCH_POLICE|ROB_BANK_DISPATCH_(MASKS|PROSTHETIC)|ROB_DEATH_DISPATCH_[123]|ROB_VEH_DISPATCH_(REPORT|RESPONSE|TRUCK|PEG)|BAN_FINAL_RAM_LAW_COMBAT[12]a)_[0-9]+$"
)).unwrap()
});
static PATROL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    "^BIL_HOUSE_SCE2_GRP2_2_[1-6]$|",
    "^(BIL_CONFR_LAW_(INSPECT(VEH)?[12]|SPLIT)|BIL_HOUSE_WAKES_COPS_TALK|IE_SRAID_COP_BANTER[123]|IE_COPSC_S4S_COPS_RET_(BAN[12]|ALT)",
    "|IE_CPDWN_V[1-5]_(COP_TO_PLAYER|COPS_LEAVE|PIC_COP|COP_PLAYER_SEE|LET_GO_COPS))_[0-9]+$"
)).unwrap()
});
static COMMANDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    "^(BIL_PRECI_RECEP_COP_CHAOS|CLB_DEAL_COP_SPOTS_JASON|CLB_TOWER_SWAT_(FIND|RAPPEL)|COA_RAID_PAYLOAD_COMBAT_COP3?|IE_POLCC_(FOLLOW|VEHICLE)_COPS)_[0-9]+$|^IE_SRAIG_IG1_RAID_[246]$|",
    "^(BIL_HOUSE_WAKES_COPS_CALL[12]|BIL_PICK_(COP_SUPPRESSED1|COPS_W4_TAUNT2?)|INT_PROLO_FOOT_COP1|BAN_FINAL_RAM_LAW_COMBAT[12]|IE_POLCC_COPS_[A-Z0-9_]+|IE_CPDWN_V[1-5]_COPS_JACK)_[0-9]+$",
    "|^INT_PROLO_CINE_COP_PICKUP(1_[24]|2_[13])$"
)).unwrap()
});
static CANDIDATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("(^|_)(COP(S|SC)?|POLICE|SHERIFF|DISP(ATCH)?|SCANNER|VCPD|SWAT|DEPUTY|OFFICER|LAW|PD|DISPATCHER)[0-9]*(_|$)").unwrap()
});
pub(super) fn family(label: &str) -> &'static str {
    if RADIO.is_match(label) {
        "radio"
    } else if PATROL.is_match(label) {
        "patrol"
    } else if COMMANDS.is_match(label) {
        "command"
    } else {
        ""
    }
}
pub(crate) fn chase(row: &Line) -> bool {
    row.archive == "audio.rpf"
        && row.label.starts_with("AMBIENT_")
        && row.bank.starts_with("audio/sfx/chase/")
}
pub(crate) fn confirmed(row: &Line) -> bool {
    chase(row) || !family(&row.label).is_empty()
}
pub(crate) fn category(row: &Line) -> &'static str {
    if chase(row) {
        return match row.bank.split('/').nth(3) {
            Some("radio") => "radio",
            Some("command") => "command",
            _ => "patrol",
        };
    }
    let group = family(&row.label);
    if !group.is_empty() {
        return group;
    }
    if matches!(row.hint.as_str(), "J" | "L" | "BJ" | "BL")
        || row.label.starts_with("INT_PROLO_CINE_COP_PICKUP")
        || matches!(
            row.label.as_str(),
            "BIL_PICK_DISPATCH_RESPONSE_1" | "AIR_HACK_COP_DISPATCH_1"
        )
    {
        return "";
    }
    if CANDIDATE.is_match(&row.label)
        || row.search.contains("all units")
        || row.search.contains("dispatch,")
        || row.search.contains("всем постам")
        || row.search.contains("диспетчер,")
    {
        "review"
    } else {
        ""
    }
}
#[derive(Serialize, Deserialize)]
struct Part {
    id: String,
    label: String,
    kind: String,
    voice: String,
    tag: String,
    text: String,
    ms: u32,
    hz: Option<u16>,
}
fn casting(label: &str, kind: &str) -> (&'static str, &'static str) {
    let odd = label.rsplit('_').next().unwrap().parse::<usize>().unwrap() % 2 == 1;
    if label.contains("MENDEZ")
        || label.starts_with("ROB_DEATH_DISPATCH")
        || label.starts_with("BIL_PRECI_MCS7_")
    {
        return ("Adam", "stern");
    }
    if label == "BIL_HOUSE_SCE2_GRP2_1_2" {
        return ("Brian", "serious");
    }
    if label.starts_with("BIL_HOUSE_SCE2_GRP2_2_") {
        return (if odd { "Laura" } else { "Brian" }, "");
    }
    if label.starts_with("CLB_TOWER_") || label.starts_with("IE_SRAIG_") {
        return ("Eric", "urgent");
    }
    if label.starts_with("COA_RAID_")
        || label == "CSC_DRT_MALL_HELI2_1"
        || label.starts_with("IE_SRAID_TRESPS")
        || label.starts_with("CMP_KSTSH_")
        || label.starts_with("IE_CSTUN_")
    {
        return ("Chris", "urgent");
    }
    if label.starts_with("BIL_PRECI_RECEP") {
        return ("Roger", "urgent");
    }
    if label.starts_with("BIL_CONFR_LAW_INSPECTVEH1_") {
        return (if odd { "Eric" } else { "Roger" }, "");
    }
    if label.starts_with("BIL_PICK_DL_SHOOTOUT") && !odd {
        return ("George", "urgent");
    }
    if label.starts_with("BIL_CONFR_DISP_") {
        return ("Daniel", "serious");
    }
    if label == "BIL_CONFR_LAW_INSPECT_DISP_1" {
        return ("Roger", "serious");
    }
    if label.starts_with("ROB_VEH_DISPATCH_") && !label.contains("RESPONSE") {
        return ("Eric", "serious");
    }
    if label.starts_with("BAN_FINAL_RAM_") {
        return (
            if label.contains("COMBAT1") {
                "Charlie"
            } else {
                "Brian"
            },
            "urgent",
        );
    }
    if kind == "radio" {
        return ("Sarah", "serious");
    }
    if label.starts_with("BIL_HOUSE_WAKES_COPS_CALL") {
        return (
            if label.contains("CALL1") {
                "Chris"
            } else {
                "George"
            },
            "urgent",
        );
    }
    if kind == "command" {
        return (
            if label.starts_with("IE_POLCC") {
                "Harry"
            } else {
                "Charlie"
            },
            "shouts",
        );
    }
    if label.starts_with("IE_SRAID") {
        return (if odd { "Chris" } else { "Brian" }, "");
    }
    if label.starts_with("BIL_HOUSE_") {
        return (if odd { "Chris" } else { "George" }, "");
    }
    (if odd { "Roger" } else { "Eric" }, "")
}
fn spoken(text: &str) -> String {
    text.replace("451-й", "четыреста пятьдесят первый")
        .replace("10-33", "десять тридцать три")
        .replace("930-й", "девятьсот тридцатый")
        .replace("около 185", "около метра восьмидесяти пяти")
        .replace("около 160", "около метра шестидесяти")
        .replace("9-я", "девятая")
        .replace("НУП", "эн у пэ")
        .replace("БТР", "бэ тэ эр")
        .replace("ОУ ", "о у ")
}
pub(super) fn scan(st: &Studio, dir: &Path) -> Result<()> {
    ensure!(
        !dir.join("selection.json").try_exists()?,
        "Для повторного отбора создай новую папку"
    );
    let (active, _) = voice_live::Table::load(&st.config.root.join("live"))?;
    let used: HashSet<_> = active
        .entries
        .iter()
        .filter(|e| e.take.is_some())
        .map(|e| e.id.as_str())
        .collect();
    let mut list = vec![];
    let mut groups = BTreeMap::new();
    let mut counts = BTreeMap::<_, [usize; 3]>::new();
    let mut catalog = vec![];
    let project = st.project.lock().unwrap();
    for row in &st.catalog.rows {
        if chase(row) {
            continue;
        }
        let kind = category(row);
        if kind.is_empty() {
            continue;
        }
        let entry = project.get(&row.id);
        let occupied = used.contains(row.id.as_str())
            || entry.is_some_and(|e| !e.takes.is_empty() || e.hidden || !e.trash.is_empty());
        let c = counts.entry(kind).or_default();
        c[0] += 1;
        c[1] += usize::from(row.status == "single");
        let text = Draft::new(row).text;
        let ready = kind != "review"
            && !occupied
            && row.status == "single"
            && !text.trim().is_empty()
            && !text.contains(['[', ']', '~']);
        catalog.push(json!({"label":row.label,"id":row.id,"kind":kind,"status":row.status,"occupied":occupied,"ready":ready,"ru":text,"en":row.en}));
        if !ready {
            continue;
        }
        c[2] += 1;
        if !st.folder(&row.id)?.join("original.wav").exists() {
            groups
                .entry((&row.archive, &row.selector))
                .or_insert_with(Vec::new)
                .push(row);
        }
        let (voice, tag) = casting(&row.label, kind);
        list.push(Part {
            id: row.id.clone(),
            label: row.label.clone(),
            kind: kind.into(),
            voice: voice.into(),
            tag: tag.into(),
            text: spoken(&text),
            ms: row.samples / 48,
            hz: None,
        });
    }
    drop(project);
    println!("Группы [все, моно, отобрано] {counts:?}");
    save(&dir.join("catalog.json"), &catalog)?;
    ensure!(
        fs2::available_space(&st.config.root)? > 2_000_000_000 && list.len() <= 2000,
        "Проверь объём работ"
    );
    for rows in groups.values() {
        crate::story_cast::unpack(st, rows)?;
    }
    for item in &mut list {
        let path = st.original(&item.id)?;
        item.hz = voice_analysis::delivery::compare_raw(&path, &path)?
            .original
            .median_hz;
    }
    list.sort_by_key(|p| {
        (
            match p.kind.as_str() {
                "radio" => 0,
                "patrol" => 1,
                _ => 2,
            },
            p.label.clone(),
        )
    });
    println!(
        "Отобрано {}, символов {}",
        list.len(),
        list.iter().map(|p| p.text.chars().count()).sum::<usize>()
    );
    save(&dir.join("selection.json"), &list)
}
pub(super) fn revise(st: &Studio, dir: &Path, source: &str) -> Result<()> {
    ensure!(
        !dir.join("takes").try_exists()? && !dir.join("selection.json").try_exists()?,
        "Нужна новая подборка для исправлений"
    );
    let input = st
        .config
        .root
        .join("acting")
        .join(source)
        .join("selection.json");
    let mut list: Vec<Part> = serde_json::from_slice(&fs::read(input)?)?;
    let mut edits: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(dir.join("edits.json"))?)?;
    list.retain_mut(|p| {
        if let Some(text) = edits.remove(&p.label) {
            p.text = text;
            if p.ms < 1200 {
                p.tag.clear()
            }
            true
        } else {
            false
        }
    });
    ensure!(
        edits.is_empty() && !list.is_empty(),
        "Проверь коды в edits.json {edits:?}"
    );
    save(&dir.join("selection.json"), &list)?;
    plan(st, dir)
}
pub(super) fn plan(st: &Studio, dir: &Path) -> Result<()> {
    ensure!(!dir.join("takes").try_exists()?, "Уже начата генерация");
    let parts: Vec<Part> = serde_json::from_slice(&fs::read(dir.join("selection.json"))?)?;
    let data = eleven::list()?;
    let voices = data["voices"].as_array().context("Нет голосов")?;
    let mut jobs = vec![];
    let mut seen = HashSet::new();
    for p in parts {
        let row = st.catalog.get(&p.id)?;
        ensure!(
            row.label == p.label
                && row.status == "single"
                && confirmed(row)
                && seen.insert(p.id.clone())
                && !p.text.trim().is_empty()
                && !p.text.contains(['[', ']', '~']),
            "Проверь {}",
            p.label
        );
        let voice = voices
            .iter()
            .find(|x| {
                x["category"] == "premade"
                    && x["name"].as_str().and_then(|s| s.split_whitespace().next())
                        == Some(p.voice.as_str())
            })
            .with_context(|| format!("Нет готового голоса {}", p.voice))?;
        let tuning = Tuning {
            stability: match p.kind.as_str() {
                "radio" => 70,
                "patrol" => 55,
                _ => 45,
            },
            similarity: 90,
            seed: Some(if dir.join("edits.json").is_file() {
                92839
            } else {
                10721
            }),
        };
        jobs.push(Trial {
            key: format!("police-{}", p.id),
            id: p.id,
            role: p.voice.to_ascii_lowercase(),
            voice: crate::arg(voice, "id")?.into(),
            profile: String::new(),
            text: p.text,
            tag: p.tag,
            mode: "police".into(),
            tuning,
        });
    }
    ensure!(!jobs.is_empty(), "Нет реплик");
    println!(
        "Запросов {}, символов с подсказками {}",
        jobs.len(),
        jobs.iter()
            .map(|j| voice_providers::prompt(&j.text, &j.tag).chars().count())
            .sum::<usize>()
    );
    save(&dir.join("plan.json"), &jobs)
}
#[test]
fn police_lines_skip_other_speakers() {
    for s in [
        "INT_PROLO_CINE_COP_PICKUP1_1",
        "INT_PROLO_CINE_COP_PICKUP2_4",
        "BIL_CONFR_LAW_APPROACH_BL_1",
        "AIR_HACK_COP_DISPATCH_1",
        "BIL_PICK_DISPATCH_RESPONSE_1",
    ] {
        assert_eq!(family(s), "")
    }
    assert_eq!(family("INT_PROLO_CINE_COP_PICKUP2_3"), "command");
    assert_eq!(family("BIL_CONFR_MENDEZ_SCANNER_SPOTTED_2"), "radio");
    assert_eq!(family("IE_SRAID_COP_BANTER1_1"), "patrol");
}
