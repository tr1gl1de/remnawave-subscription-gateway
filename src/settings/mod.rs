//! Blocked-response settings: built-in defaults < global layer < per-device override layer.
//!
//! Layers are sparse JSON objects. Merge rules:
//! - a missing key inherits from the layer below;
//! - `null` on a nullable field clears it (stored as `null`);
//! - `null` on a non-nullable field removes it from the layer, so it inherits again;
//! - arrays and scalars replace; objects merge recursively.
//!
//! The merged document is validated as a whole before it is accepted.

pub mod snapshot;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

pub const MAX_GLOBAL_BYTES: usize = 32 * 1024;
pub const MAX_OVERRIDE_BYTES: usize = 16 * 1024;

/// Keys whose `null` means "inherit" rather than "clear".
const NON_NULLABLE: &[&[&str]] = &[
    &["announce", "text"],
    &["placeholderHosts"],
    &["clients", "happ", "infoEnabled"],
    &["clients", "happ", "infoColor"],
    &["announce"],
    &["clients"],
    &["clients", "happ"],
    &["clients", "incy"],
];

/// A three-state optional: absent (inherit/derive), explicitly null, or a value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Field<T> {
    #[default]
    Unset,
    Null,
    Value(T),
}

impl<T> Field<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Field<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Option::<T>::deserialize(d)? {
            Some(v) => Self::Value(v),
            None => Self::Null,
        })
    }
}

impl<T: Serialize> Serialize for Field<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Value(v) => v.serialize(s),
            _ => s.serialize_none(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Announce {
    pub text: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HappInfoColor {
    Red,
    #[default]
    Blue,
    Green,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HappSettings {
    #[serde(default)]
    pub info_enabled: bool,
    #[serde(default)]
    pub info_color: HappInfoColor,
    #[serde(default)]
    pub info_text: Option<String>,
    #[serde(default)]
    pub button_text: Option<String>,
    /// Absent: derived from `supportUrl`. `null`: no button link.
    #[serde(default)]
    pub button_url: Field<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IncySettings {
    #[serde(default)]
    pub profile_description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientSettings {
    #[serde(default)]
    pub happ: HappSettings,
    #[serde(default)]
    pub incy: IncySettings,
}

/// The effective, validated blocked-response configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResponseSettings {
    pub announce: Announce,
    #[serde(default)]
    pub support_url: Option<String>,
    pub placeholder_hosts: Vec<String>,
    /// Hours, as Happ and INCY read `profile-update-interval`.
    #[serde(default)]
    pub profile_update_interval: Option<u32>,
    #[serde(default)]
    pub clients: ClientSettings,
}

impl ResponseSettings {
    pub fn happ_button_url(&self) -> Option<&str> {
        match &self.clients.happ.button_url {
            Field::Value(v) => Some(v),
            Field::Null => None,
            Field::Unset => self.support_url.as_deref(),
        }
    }
}

/// Built-in defaults as a JSON layer.
pub fn defaults_layer() -> Value {
    json!({
        "announce": { "text": "Устройство заблокировано. Обратитесь в службу поддержки.", "url": null },
        "supportUrl": null,
        "placeholderHosts": [
            "Устройство заблокировано",
            "Обратитесь в службу поддержки",
            "После разблокировки обновите подписку"
        ],
        "profileUpdateInterval": null,
        "clients": {
            "happ": { "infoEnabled": false, "infoColor": "red", "infoText": null, "buttonText": null },
            "incy": { "profileDescription": null }
        }
    })
}

pub fn builtin_defaults() -> ResponseSettings {
    resolve(&[&defaults_layer()]).expect("built-in defaults are valid")
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ValidationIssue {
    pub field: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("invalid blocked-response settings")]
pub struct SettingsError(pub Vec<ValidationIssue>);

fn issue(field: impl Into<String>, message: impl Into<String>) -> ValidationIssue {
    ValidationIssue {
        field: field.into(),
        message: message.into(),
    }
}

/// Merge a patch into a layer, producing the new sparse layer.
pub fn apply_patch(layer: &Value, patch: &Value) -> Result<Value, SettingsError> {
    let Value::Object(patch) = patch else {
        return Err(SettingsError(vec![issue("", "expected a JSON object")]));
    };
    let mut base = match layer {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    patch_object(&mut base, patch, &mut Vec::new());
    Ok(Value::Object(base))
}

fn patch_object(base: &mut Map<String, Value>, patch: &Map<String, Value>, path: &mut Vec<String>) {
    for (k, v) in patch {
        path.push(k.clone());
        let non_nullable = NON_NULLABLE.iter().any(|p| p.iter().eq(path.iter()));
        match v {
            Value::Null if non_nullable => {
                base.remove(k);
            }
            Value::Object(child) => {
                let entry = base
                    .entry(k.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !entry.is_object() {
                    *entry = Value::Object(Map::new());
                }
                patch_object(entry.as_object_mut().expect("object"), child, path);
            }
            other => {
                base.insert(k.clone(), other.clone());
            }
        }
        path.pop();
    }
}

/// Overlay layers (lowest first) and return the merged JSON.
pub fn merge_layers(layers: &[&Value]) -> Value {
    let mut out = Map::new();
    for layer in layers {
        if let Value::Object(m) = layer {
            overlay(&mut out, m);
        }
    }
    Value::Object(out)
}

fn overlay(base: &mut Map<String, Value>, top: &Map<String, Value>) {
    for (k, v) in top {
        match (base.get_mut(k), v) {
            (Some(Value::Object(b)), Value::Object(t)) => overlay(b, t),
            _ => {
                base.insert(k.clone(), v.clone());
            }
        }
    }
}

/// Merge layers on top of the built-in defaults and validate the result.
pub fn resolve(layers: &[&Value]) -> Result<ResponseSettings, SettingsError> {
    let merged = merge_layers(layers);
    let settings: ResponseSettings = serde_json::from_value(merged)
        .map_err(|e| SettingsError(vec![issue("", e.to_string())]))?;
    validate(&settings)?;
    Ok(settings)
}

pub fn resolve_with_defaults(
    global: &Value,
    device: Option<&Value>,
) -> Result<ResponseSettings, SettingsError> {
    let defaults = defaults_layer();
    let mut layers = vec![&defaults, global];
    if let Some(d) = device {
        layers.push(d);
    }
    resolve(&layers)
}

pub fn check_size(layer: &Value, max: usize, field: &str) -> Result<(), SettingsError> {
    let len = serde_json::to_vec(layer)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if len > max {
        return Err(SettingsError(vec![issue(
            field,
            format!("must serialize to at most {max} bytes"),
        )]));
    }
    Ok(())
}

fn check_text(issues: &mut Vec<ValidationIssue>, field: &str, value: &str, max_chars: usize) {
    if value.trim().is_empty() {
        issues.push(issue(field, "must not be empty"));
    }
    if value.chars().count() > max_chars {
        issues.push(issue(
            field,
            format!("must be at most {max_chars} characters"),
        ));
    }
    if value.chars().any(|c| c.is_control() && c != '\n') {
        issues.push(issue(field, "must not contain control characters"));
    }
}

fn check_single_line(
    issues: &mut Vec<ValidationIssue>,
    field: &str,
    value: &str,
    max_chars: usize,
) {
    check_text(issues, field, value, max_chars);
    if value.contains('\n') {
        issues.push(issue(field, "must be a single line"));
    }
}

pub fn check_https_url(issues: &mut Vec<ValidationIssue>, field: &str, value: &str) {
    match laravel::http::client::reqwest::Url::parse(value) {
        Ok(u)
            if u.scheme() == "https"
                && u.host_str().is_some_and(|h| !h.is_empty())
                && u.username().is_empty()
                && u.password().is_none()
                && value.len() <= 2048
                && !value.chars().any(|c| c.is_control() || c.is_whitespace()) => {}
        _ => issues.push(issue(
            field,
            "must be an https URL without credentials, at most 2048 characters",
        )),
    }
}

pub fn validate(s: &ResponseSettings) -> Result<(), SettingsError> {
    let mut issues = Vec::new();
    check_text(&mut issues, "announce.text", &s.announce.text, 200);
    if let Some(u) = &s.announce.url {
        check_https_url(&mut issues, "announce.url", u);
    }
    if let Some(u) = &s.support_url {
        check_https_url(&mut issues, "supportUrl", u);
    }
    if s.placeholder_hosts.is_empty() || s.placeholder_hosts.len() > 10 {
        issues.push(issue("placeholderHosts", "must contain 1 to 10 entries"));
    }
    for (i, h) in s.placeholder_hosts.iter().enumerate() {
        check_single_line(&mut issues, &format!("placeholderHosts[{i}]"), h, 128);
        if s.placeholder_hosts[..i].contains(h) || h == crate::render::MIHOMO_GROUP {
            issues.push(issue(
                format!("placeholderHosts[{i}]"),
                "must be unique and not \"Proxy\"",
            ));
        }
    }
    if let Some(h) = s.profile_update_interval
        && !(1..=168).contains(&h)
    {
        issues.push(issue(
            "profileUpdateInterval",
            "must be from 1 to 168 hours",
        ));
    }
    let happ = &s.clients.happ;
    if let Some(t) = &happ.info_text {
        check_text(&mut issues, "clients.happ.infoText", t, 200);
    }
    if happ.info_enabled && happ.info_text.is_none() {
        issues.push(issue(
            "clients.happ.infoText",
            "is required when infoEnabled is true",
        ));
    }
    if let Some(t) = &happ.button_text {
        check_single_line(&mut issues, "clients.happ.buttonText", t, 25);
    }
    if let Field::Value(u) = &happ.button_url {
        check_https_url(&mut issues, "clients.happ.buttonUrl", u);
    }
    if let Some(t) = &s.clients.incy.profile_description {
        check_text(&mut issues, "clients.incy.profileDescription", t, 200);
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(SettingsError(issues))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_no_support_links() {
        let d = builtin_defaults();
        assert_eq!(d.support_url, None);
        assert_eq!(d.announce.url, None);
        assert_eq!(d.happ_button_url(), None);
        assert_eq!(d.placeholder_hosts.len(), 3);
        assert_eq!(d.placeholder_hosts[0], "Устройство заблокировано");
    }

    #[test]
    fn inheritance_global_then_device() {
        let global =
            json!({"supportUrl": "https://support.example.com", "announce": {"text": "Global"}});
        let device = json!({"announce": {"text": "Device"}});
        let s = resolve_with_defaults(&global, Some(&device)).unwrap();
        assert_eq!(s.announce.text, "Device");
        assert_eq!(
            s.support_url.as_deref(),
            Some("https://support.example.com")
        );
        // Button URL derives from supportUrl when not set.
        assert_eq!(s.happ_button_url(), Some("https://support.example.com"));
    }

    #[test]
    fn explicit_null_clears_optional_and_stops_derivation() {
        let global = json!({"supportUrl": "https://support.example.com"});
        let device = json!({"supportUrl": null, "clients": {"happ": {"buttonUrl": null}}});
        let s = resolve_with_defaults(&global, Some(&device)).unwrap();
        assert_eq!(s.support_url, None);
        assert_eq!(s.happ_button_url(), None);
    }

    #[test]
    fn patch_null_on_required_field_reinherits() {
        let layer = json!({"announce": {"text": "Custom"}});
        let next = apply_patch(&layer, &json!({"announce": {"text": null}})).unwrap();
        assert_eq!(next, json!({"announce": {}}));
        let s = resolve_with_defaults(&next, None).unwrap();
        assert_eq!(s.announce.text, builtin_defaults().announce.text);
    }

    #[test]
    fn arrays_replace() {
        let layer = apply_patch(&json!({}), &json!({"placeholderHosts": ["Only one"]})).unwrap();
        let s = resolve_with_defaults(&layer, None).unwrap();
        assert_eq!(s.placeholder_hosts, vec!["Only one".to_owned()]);
    }

    #[test]
    fn validation_rejects_unsafe_values() {
        for bad in [
            json!({"supportUrl": "http://insecure.example.com"}),
            json!({"supportUrl": "https://user:pw@example.com"}),
            json!({"supportUrl": "javascript:alert(1)"}),
            json!({"announce": {"text": "line\r\nInjected: header"}}),
            json!({"announce": {"text": "x".repeat(201)}}),
            json!({"placeholderHosts": []}),
            json!({"placeholderHosts": vec!["h"; 11]}),
            json!({"placeholderHosts": ["two\nlines"]}),
            json!({"profileUpdateInterval": 0}),
            json!({"clients": {"happ": {"buttonText": "x".repeat(26)}}}),
            json!({"clients": {"happ": {"infoEnabled": true}}}),
            json!({"unknownField": 1}),
            json!({"clients": {"happ": {"rawHeaders": {"x": "y"}}}}),
        ] {
            assert!(resolve_with_defaults(&bad, None).is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn unicode_is_preserved() {
        let s = resolve_with_defaults(&json!({"announce": {"text": "Доступ 🚫 закрыт"}}), None)
            .unwrap();
        assert_eq!(s.announce.text, "Доступ 🚫 закрыт");
    }

    #[test]
    fn size_limits() {
        let big = json!({"announce": {"text": "x".repeat(20_000)}});
        assert!(check_size(&big, MAX_OVERRIDE_BYTES, "responseOverride").is_err());
        assert!(check_size(&json!({}), MAX_OVERRIDE_BYTES, "responseOverride").is_ok());
    }
}
