//! Server-assigned authorship. Draft changes and their history share the same atomic shard.
use crate::{
    arg,
    catalog::{Draft, Entry},
    studio::{self, Studio},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Author {
    pub id: String,
    pub name: String,
    pub role: String,
}
impl Author {
    pub fn owner(&self) -> bool {
        self.id == "owner"
    }
    pub fn editor(&self) -> bool {
        self.owner() || self.role == "editor"
    }
    pub fn allow(&self, v: &Value) -> Result<()> {
        if self.owner() {
            return Ok(());
        }
        match arg(v, "op")? {
            "info" | "jobs" | "line" | "list" | "audio" | "parts" | "matches" | "voices"
            | "review" | "feed" | "changes" | "compareList" | "compareAudio" | "liveStatus"
            | "sceneList" | "sceneAudio" => Ok(()),
            "profiles"
                if matches!(
                    v["action"].as_str().unwrap_or("list"),
                    "list" | "page" | "compare"
                ) =>
            {
                Ok(())
            }
            "save" | "montageDraft" | "preview" | "fragment" | "importPart" | "montage"
            | "record" | "recognize" | "compareImport"
                if self.editor() =>
            {
                Ok(())
            }
            _ => bail!("Недостаточно прав для этого действия"),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Member {
    author: Author,
    hash: String,
    disabled: bool,
}
pub struct Access {
    pub enabled: bool,
    pub port: u16,
    token: String,
    owner: Author,
    path: PathBuf,
    members: Mutex<Vec<Member>>,
}
fn hash(s: &str) -> String {
    blake3::hash(s.as_bytes()).to_hex().to_string()
}
impl Access {
    pub fn new(root: &Path, enabled: bool, port: u16) -> Result<Self> {
        let path = root.join("team.json");
        let name = std::env::var("VOICE_STUDIO_OWNER")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Режиссёр".to_string());
        let members = if enabled && path.is_file() {
            serde_json::from_slice(&fs::read(&path)?)?
        } else {
            vec![]
        };
        Ok(Self {
            enabled,
            port,
            path,
            token: studio::id(),
            owner: Author {
                id: "owner".into(),
                name,
                role: "owner".into(),
            },
            members: Mutex::new(members),
        })
    }
    pub fn page_token(&self, addr: SocketAddr, host: &str) -> Result<&str> {
        let local = addr.ip().is_loopback()
            && (host == format!("127.0.0.1:{}", self.port)
                || host == format!("localhost:{}", self.port));
        if local {
            return Ok(&self.token);
        }
        ensure!(self.enabled, "Только локальный доступ");
        let address: SocketAddr = host.parse().context("Укажи IP компьютера и порт")?;
        ensure!(
            address.is_ipv4() && address.port() == self.port,
            "Неверный адрес"
        );
        Ok("")
    }
    pub fn authenticate(&self, local: &str, token: &str) -> Result<Author> {
        if !local.is_empty() && self.token == token {
            return Ok(self.owner.clone());
        }
        ensure!(self.enabled && token.len() == 32, "Войди по приглашению");
        let digest = hash(token);
        self.members
            .lock()
            .unwrap()
            .iter()
            .find(|m| !m.disabled && m.hash == digest)
            .map(|m| m.author.clone())
            .context("Приглашение недействительно или отозвано")
    }
    pub fn manage(&self, a: &Author, v: &Value) -> Result<Value> {
        ensure!(
            a.owner() && self.enabled,
            "Управление доступно на компьютере студии в режиме команды"
        );
        let mut members = self.members.lock().unwrap();
        let mut list = members.clone();
        let mut key = None;
        match arg(v, "action")? {
            "invite" => {
                let name = arg(v, "name")?.trim();
                ensure!(
                    (1..=48).contains(&name.chars().count()) && !name.chars().any(char::is_control),
                    "Укажи имя до 48 знаков"
                );
                ensure!(
                    name.to_lowercase() != self.owner.name.to_lowercase()
                        && !list
                            .iter()
                            .any(|m| !m.disabled
                                && m.author.name.to_lowercase() == name.to_lowercase()),
                    "Это имя уже занято"
                );
                let role = arg(v, "role")?;
                ensure!(matches!(role, "editor" | "reviewer"), "Неизвестная роль");
                let token = studio::id();
                if let Some(m) = list
                    .iter_mut()
                    .find(|m| m.disabled && m.author.name.to_lowercase() == name.to_lowercase())
                {
                    m.hash = hash(&token);
                    m.disabled = false;
                    m.author.role = role.into();
                } else {
                    list.push(Member {
                        author: Author {
                            id: studio::id(),
                            name: name.into(),
                            role: role.into(),
                        },
                        hash: hash(&token),
                        disabled: false,
                    });
                }
                key = Some(token);
            }
            "revoke" => {
                let id = arg(v, "member")?;
                let member = list
                    .iter_mut()
                    .find(|m| m.author.id == id)
                    .context("Участник не найден")?;
                member.disabled = true;
            }
            "list" => {}
            _ => bail!("Неизвестная команда"),
        }
        if v["action"] != "list" {
            let tmp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
            serde_json::to_writer(tmp.as_file(), &list)?;
            tmp.as_file().sync_all()?;
            tmp.persist(&self.path)?;
            *members = list;
        }
        Ok(
            json!({"key":key,"members":members.iter().filter(|m|!m.disabled).map(|m|&m.author).collect::<Vec<_>>()}),
        )
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub author: Author,
    pub time: u64,
    pub kind: String,
    pub note: String,
    pub target: String,
    pub draft: Option<Draft>,
    pub previous: Option<Draft>,
}
pub fn revision(d: &Draft) -> String {
    blake3::hash(&serde_json::to_vec(d).expect("serializable draft"))
        .to_hex()
        .to_string()
}
fn event(a: &Author, kind: &str, note: &str, target: &str) -> Event {
    Event {
        id: studio::id(),
        author: a.clone(),
        time: studio::now(),
        kind: kind.into(),
        note: note.into(),
        target: target.into(),
        draft: None,
        previous: None,
    }
}
pub fn annotate(e: &mut Entry, a: &Author, kind: &str, note: &str, target: &str) {
    e.history.push(event(a, kind, note, target));
}
fn edit(e: &mut Entry, a: &Author, v: &Value, team: bool) -> Result<Value> {
    let d: Draft = serde_json::from_value(v["draft"].clone())?;
    d.check()?;
    let rev = revision(&e.draft);
    let next = revision(&d);
    let stale = (team || v.get("base").is_some()) && v["base"].as_str() != Some(rev.as_str());
    if rev != next {
        let mut change = event(a, if stale { "conflict" } else { "edit" }, "", "");
        change.draft = Some(d.clone());
        change.previous = Some(e.draft.clone());
        if !stale {
            e.draft = d;
        }
        e.history.push(change);
    }
    Ok(
        json!({"conflict":stale&&rev!=next,"revision":revision(&e.draft),"draft":e.draft,"last":e.history.last()}),
    )
}
pub fn write(st: &Studio, a: &Author, v: &Value, team: bool) -> Result<Value> {
    let id = arg(v, "id")?;
    let mut result = json!(true);
    st.update(id, |e| {
        if v["op"] == "save" {
            ensure!(a.editor(), "Нужна роль редактора");
            result = edit(e, a, v, team)?;
            return Ok(());
        }
        let kind = arg(v, "kind")?;
        let note = v["note"].as_str().unwrap_or("").trim();
        ensure!(
            note.chars().count() <= 1800,
            "Сообщение длиннее 1800 знаков"
        );
        let target = v["target"].as_str().unwrap_or("");
        let mut item = event(a, kind, note, target);
        match kind {
            "comment" => {
                ensure!(!note.is_empty(), "Напиши комментарий");
                ensure!(
                    target.is_empty() || e.takes.iter().any(|t| t.id == target),
                    "Дубль не найден"
                );
            }
            "suggest" => {
                let mut d = e.draft.clone();
                d.text = arg(v, "text")?.trim().to_owned();
                ensure!(!d.text.is_empty(), "Введи текст");
                d.check()?;
                item.previous = Some(e.draft.clone());
                item.draft = Some(d);
            }
            "accept" | "reject" => {
                ensure!(a.editor(), "Нужна роль редактора");
                let p = e
                    .history
                    .iter()
                    .find(|p| p.id == target && matches!(p.kind.as_str(), "suggest" | "conflict"))
                    .context("Вариант не найден")?;
                ensure!(
                    !e.history
                        .iter()
                        .any(|x| x.target == target
                            && matches!(x.kind.as_str(), "accept" | "reject")),
                    "Уже рассмотрено"
                );
                if kind == "accept" {
                    ensure!(
                        v["base"] == revision(&e.draft),
                        "Текст изменился. Обнови реплику и сверь вариант"
                    );
                    let d = p.draft.clone().context("Нет версии")?;
                    item.previous = Some(e.draft.clone());
                    if p.kind == "conflict" {
                        let fields = v["fields"].as_array().context("Выбери изменения")?;
                        ensure!(!fields.is_empty(), "Отметь хотя бы одно изменение");
                        let mut merged = serde_json::to_value(&e.draft)?;
                        let selected = serde_json::to_value(&d)?;
                        for k in fields {
                            let name = k.as_str().context("Неверное поле")?;
                            ensure!(selected.get(name).is_some(), "Неизвестное поле");
                            merged[name] = selected[name].clone();
                        }
                        e.draft = serde_json::from_value(merged)?;
                        e.draft.check()?;
                    } else {
                        e.draft.text = d.text;
                    }
                    item.draft = Some(e.draft.clone());
                }
            }
            _ => bail!("Неизвестное действие"),
        }
        e.history.push(item);
        Ok(())
    })?;
    Ok(result)
}
pub fn feed(st: &Studio, v: &Value) -> Result<Value> {
    let id = v["id"].as_str().unwrap_or("");
    let project = st.project.lock().unwrap();
    let mut feed = vec![];
    for (line, e) in project.iter() {
        if !id.is_empty() && id != line {
            continue;
        }
        let mut open = BTreeSet::new();
        for x in e.history.iter().rev() {
            if x.kind == "accept" || x.kind == "reject" {
                open.insert(&x.target);
            }
            let pending =
                matches!(x.kind.as_str(), "suggest" | "conflict") && !open.contains(&x.id);
            if v["pending"] == true && !pending {
                continue;
            }
            feed.push((x.time, line, x, pending));
        }
    }
    feed.sort_by_key(|x| std::cmp::Reverse(x.0));
    Ok(Value::Array(feed.into_iter().take(200).map(|(_,line,x,pending)|json!({"line":line,"event":x,"pending":pending,"wave":st.catalog.get(line).ok().map(|r|&r.wave)})).collect()))
}
use std::collections::BTreeSet;
