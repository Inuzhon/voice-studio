use serde::{Deserialize, Serialize};
use voice_analysis::splice;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub edit: splice::Edit,
    #[serde(default)]
    pub note: String,
    /// Empty for transforms, otherwise "take:<id>" or "part:<id>".
    #[serde(default)]
    pub donor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub base: String,
    pub steps: Vec<Step>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Montage {
    pub recipe: Recipe,
    pub reports: Vec<splice::Report>,
    pub digest: String,
}
