//! Uploader configuration (ShareX `UploadersConfig.json`): per-service credentials and the
//! list of custom uploaders (`.sxcu`).

use crate::upload::custom::CustomUploaderItem;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Settings a worker changed: `(service id, {changed key: new value})`. Removed keys are
/// `null`. Only these keys are merged back, so concurrent edits (other workers, the user)
/// to other services or other keys of the same service are preserved.
pub type ServiceChanges = Vec<(String, Map<String, Value>)>;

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

    /// Keys of each service that differ between `before` (the worker's starting snapshot) and
    /// `self` (the snapshot after the worker ran).
    pub fn changes_since(&self, before: &UploadersConfig) -> ServiceChanges {
        let empty = Map::new();
        let mut out = ServiceChanges::new();
        for (id, after) in &self.services {
            let old = before
                .services
                .get(id)
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            let new = after.as_object().unwrap_or(&empty);
            let mut changed: Map<String, Value> = new
                .iter()
                .filter(|(k, v)| old.get(*k) != Some(*v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for k in old.keys().filter(|k| !new.contains_key(*k)) {
                changed.insert(k.clone(), Value::Null);
            }
            if !changed.is_empty() {
                out.push((id.clone(), changed));
            }
        }
        out
    }

    /// Apply [`ServiceChanges`] key by key. Returns whether anything changed.
    pub fn apply_changes(&mut self, changes: ServiceChanges) -> bool {
        let mut changed = false;
        for (id, keys) in changes {
            let entry = self
                .services
                .entry(id)
                .or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            let obj = entry.as_object_mut().expect("object");
            for (k, v) in keys {
                if v.is_null() {
                    changed |= obj.remove(&k).is_some();
                } else if obj.get(&k) != Some(&v) {
                    obj.insert(k, v);
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg(services: Value) -> UploadersConfig {
        serde_json::from_value(json!({ "services": services })).unwrap()
    }

    #[test]
    fn changes_only_contain_keys_the_worker_changed() {
        let before = cfg(json!({
            "box": {"client_id": "c", "access_token": "a1", "refresh_token": "r1"},
            "imgur": {"client_id": "x"}
        }));
        let mut after = before.clone();
        after.services.get_mut("box").unwrap()["access_token"] = json!("a2");
        after.services.get_mut("box").unwrap()["refresh_token"] = json!("r2");
        let changes = after.changes_since(&before);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].0, "box");
        assert_eq!(
            Value::Object(changes[0].1.clone()),
            json!({"access_token": "a2", "refresh_token": "r2"})
        );
        assert!(before.changes_since(&before).is_empty());
    }

    #[test]
    fn merge_keeps_concurrent_edits() {
        let before = cfg(json!({
            "box": {"client_id": "c", "access_token": "a1", "refresh_token": "r1"},
            "imgur": {"client_id": "x"}
        }));
        // Worker A refreshes the Box tokens (the single-use refresh token is rotated).
        let mut a = before.clone();
        a.services.get_mut("box").unwrap()["access_token"] = json!("a2");
        a.services.get_mut("box").unwrap()["refresh_token"] = json!("r2");
        // Meanwhile the user edits imgur and the Box client id in the live config.
        let mut live = before.clone();
        live.services.get_mut("imgur").unwrap()["client_id"] = json!("y");
        live.services.get_mut("box").unwrap()["client_id"] = json!("c2");
        assert!(live.apply_changes(a.changes_since(&before)));
        // Worker B started from the same stale snapshot and changed nothing: no revert.
        let b = before.clone();
        assert!(!live.apply_changes(b.changes_since(&before)));
        assert_eq!(
            live.services["box"],
            json!({"client_id": "c2", "access_token": "a2", "refresh_token": "r2"})
        );
        assert_eq!(live.services["imgur"], json!({"client_id": "y"}));
    }

    #[test]
    fn new_service_and_removed_keys() {
        let before = cfg(json!({"s": {"a": 1, "b": 2}}));
        let after = cfg(json!({"s": {"a": 1}, "n": {"k": "v"}}));
        let mut live = before.clone();
        assert!(live.apply_changes(after.changes_since(&before)));
        assert_eq!(live, after);
    }
}
