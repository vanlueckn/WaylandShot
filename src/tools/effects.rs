//! Image effects / watermark preset applied by the "Add image effects" after-capture task.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct EffectsPreset {
    pub name: String,
}
