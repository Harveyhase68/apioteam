use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// Application preferences, stored in the `setting` table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export, export_to = "app.ts")]
pub struct Preferences {
    pub theme: Theme,
    /// Panel group → panel → size in percent.
    pub layouts: BTreeMap<String, BTreeMap<String, f64>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "app.ts")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}
