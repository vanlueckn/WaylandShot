//! Uploader configuration (ShareX `UploadersConfig.json`): per-service credentials and the
//! list of custom uploaders (`.sxcu`).

use crate::upload::custom::CustomUploaderItem;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct UploadersConfig {
    /// Service id → settings object (fields described by each service's `fields()`).
    pub services: BTreeMap<String, Value>,
    pub custom_uploaders: Vec<CustomUploaderItem>,
}

impl UploadersConfig {
    pub fn service(&self, id: &str) -> Value {
        self.services
            .get(id)
            .cloned()
            .unwrap_or_else(|| Value::Object(Default::default()))
    }

    pub fn set_service(&mut self, id: &str, value: Value) {
        self.services.insert(id.to_string(), value);
    }

    pub fn typed<T: DeserializeOwned + Default>(&self, id: &str) -> T {
        self.services
            .get(id)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }

    pub fn custom(&self, name: &str) -> Option<&CustomUploaderItem> {
        self.custom_uploaders.iter().find(|c| c.name == name)
    }

    /// Add or replace (by name) a custom uploader.
    pub fn add_custom(&mut self, item: CustomUploaderItem) -> usize {
        if let Some(i) = self
            .custom_uploaders
            .iter()
            .position(|c| c.name == item.name)
        {
            self.custom_uploaders[i] = item;
            i
        } else {
            self.custom_uploaders.push(item);
            self.custom_uploaders.len() - 1
        }
    }
}
