use crate::catalog::Draft;
use serde::{Deserialize, Serialize};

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
