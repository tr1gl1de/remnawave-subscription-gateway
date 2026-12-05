//! The current global settings, swapped atomically; the hot path never queries the database.

use std::sync::Arc;

use arc_swap::ArcSwap;
use serde_json::Value;

use super::{ResponseSettings, builtin_defaults, resolve_with_defaults};

#[derive(Debug, Clone)]
pub struct GlobalSnapshot {
    /// The persisted version, or 0 for built-in defaults.
    pub version: i64,
    pub layer: Value,
    pub effective: Arc<ResponseSettings>,
}

pub struct SettingsStore {
    current: ArcSwap<GlobalSnapshot>,
}

impl Default for SettingsStore {
    fn default() -> Self {
        Self {
            current: ArcSwap::from_pointee(GlobalSnapshot {
                version: 0,
                layer: Value::Object(Default::default()),
                effective: Arc::new(builtin_defaults()),
            }),
        }
    }
}

impl SettingsStore {
    pub fn load(&self) -> Arc<GlobalSnapshot> {
        self.current.load_full()
    }

    /// Install a persisted layer. An invalid layer is rejected and the last valid snapshot stays.
    pub fn install(&self, version: i64, layer: Value) -> Result<(), super::SettingsError> {
        let effective = resolve_with_defaults(&layer, None)?;
        let current = self.current.load();
        if version < current.version {
            return Ok(()); // never go backwards
        }
        self.current.store(Arc::new(GlobalSnapshot {
            version,
            layer,
            effective: Arc::new(effective),
        }));
        Ok(())
    }

    /// Effective settings for a device. An invalid override falls back to the global settings,
    /// so a configuration problem can never bypass a confirmed block.
    pub fn effective_for(
        &self,
        device_override: Option<&Value>,
    ) -> (Arc<GlobalSnapshot>, Arc<ResponseSettings>, bool) {
        let snap = self.load();
        match device_override {
            None => {
                let eff = Arc::clone(&snap.effective);
                (snap, eff, true)
            }
            Some(o) => match resolve_with_defaults(&snap.layer, Some(o)) {
                Ok(s) => (snap, Arc::new(s), true),
                Err(_) => {
                    let eff = Arc::clone(&snap.effective);
                    (snap, eff, false)
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_last_valid_and_never_goes_backwards() {
        let s = SettingsStore::default();
        s.install(2, json!({"announce": {"text": "v2"}})).unwrap();
        assert!(s.install(3, json!({"supportUrl": "ftp://x"})).is_err());
        assert_eq!(s.load().effective.announce.text, "v2");
        s.install(1, json!({"announce": {"text": "v1"}})).unwrap();
        assert_eq!(s.load().version, 2);
    }

    #[test]
    fn invalid_override_falls_back_to_global() {
        let s = SettingsStore::default();
        let (_, eff, ok) = s.effective_for(Some(&json!({"supportUrl": "http://bad"})));
        assert!(!ok);
        assert_eq!(eff.support_url, None);
    }
}
