//! Request body and query parsing for the management API.
//!
//! Handlers read the raw body and parse it here, so every problem becomes the API's error
//! envelope: `400` for a body that isn't a JSON object, `422` with one issue per invalid field.
//! Messages name fields but never echo submitted values.

use laravel::axum::body::Bytes;
use laravel::time::Timestamp;
use serde_json::{Map, Value};

use super::error::{ApiError, issue};
use crate::domain::{DeviceKey, is_valid_hwid, is_valid_short_id};
use crate::settings::ValidationIssue;

/// Longest internal block reason, in characters.
pub const MAX_REASON_CHARS: usize = 1000;
/// Most items in one bulk request.
pub const MAX_BULK_ITEMS: usize = 100;
/// Most approved devices in one access policy.
pub const MAX_ALLOWED_HWIDS: usize = 200;

/// Parse the body as a JSON object. An empty body is `{}` when `allow_empty`.
pub fn object(body: &Bytes, allow_empty: bool) -> Result<Map<String, Value>, ApiError> {
    if allow_empty && body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(ApiError::bad_request(
            "invalid_body",
            "The request body must be a JSON object.",
        )),
        Err(_) => Err(ApiError::bad_request(
            "invalid_json",
            "The request body is not valid JSON.",
        )),
    }
}

/// Collects field issues for one JSON object, with a path prefix such as `items[3].`.
pub struct Fields<'a> {
    obj: &'a Map<String, Value>,
    prefix: String,
    pub issues: &'a mut Vec<ValidationIssue>,
}

impl<'a> Fields<'a> {
    pub fn new(
        obj: &'a Map<String, Value>,
        prefix: impl Into<String>,
        issues: &'a mut Vec<ValidationIssue>,
    ) -> Self {
        Self {
            obj,
            prefix: prefix.into(),
            issues,
        }
    }

    pub fn path(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    pub fn fail(&mut self, key: &str, message: &str) {
        let field = self.path(key);
        self.issues.push(issue(field, message));
    }

    /// Reject fields other than `allowed`.
    pub fn only(&mut self, allowed: &[&str]) {
        let unknown: Vec<String> = self
            .obj
            .keys()
            .filter(|k| !allowed.contains(&k.as_str()))
            .cloned()
            .collect();
        for k in unknown {
            self.fail(&k, "is not a known field");
        }
    }

    pub fn get(&self, key: &str) -> Option<&'a Value> {
        self.obj.get(key).filter(|v| !v.is_null())
    }

    pub fn required_str(&mut self, key: &str) -> Option<String> {
        match self.obj.get(key) {
            Some(Value::String(s)) => Some(s.clone()),
            None | Some(Value::Null) => {
                self.fail(key, "is required");
                None
            }
            Some(_) => {
                self.fail(key, "must be a string");
                None
            }
        }
    }

    /// Absent or `null` is `Ok(None)`.
    pub fn optional_str(&mut self, key: &str) -> Option<String> {
        match self.obj.get(key) {
            Some(Value::String(s)) => Some(s.clone()),
            None | Some(Value::Null) => None,
            Some(_) => {
                self.fail(key, "must be a string or null");
                None
            }
        }
    }

    /// Absent or `null` is `None`; anything but an object is an issue.
    pub fn optional_object(&mut self, key: &str) -> Option<Value> {
        match self.obj.get(key) {
            Some(v @ Value::Object(_)) => Some(v.clone()),
            None | Some(Value::Null) => None,
            Some(_) => {
                self.fail(key, "must be an object or null");
                None
            }
        }
    }

    pub fn required_object(&mut self, key: &str) -> Option<Value> {
        match self.obj.get(key) {
            Some(v @ Value::Object(_)) => Some(v.clone()),
            None | Some(Value::Null) => {
                self.fail(key, "is required");
                None
            }
            Some(_) => {
                self.fail(key, "must be an object");
                None
            }
        }
    }

    /// A required `shortId`, matched exactly (never normalised).
    pub fn short_id(&mut self) -> Option<String> {
        let short_id = self.required_str("shortId")?;
        if !is_valid_short_id(&short_id) {
            self.fail(
                "shortId",
                "must be 1 to 128 characters: letters, digits, '-', '_', '.', '~'",
            );
            return None;
        }
        Some(short_id)
    }

    pub fn required_bool(&mut self, key: &str) -> Option<bool> {
        match self.get(key) {
            Some(Value::Bool(b)) => Some(*b),
            None => {
                self.fail(key, "is required");
                None
            }
            Some(_) => {
                self.fail(key, "must be true or false");
                None
            }
        }
    }

    /// A required integer from 0.
    pub fn revision(&mut self, key: &str) -> Option<i64> {
        match self.get(key).map(Value::as_i64) {
            Some(Some(n)) if n >= 0 => Some(n),
            None => {
                self.fail(key, "is required");
                None
            }
            Some(_) => {
                self.fail(key, "must be an integer from 0");
                None
            }
        }
    }

    /// A required array of at most [`MAX_ALLOWED_HWIDS`] HWIDs, sorted and without duplicates.
    pub fn hwids(&mut self, key: &str) -> Option<Vec<String>> {
        let items = match self.get(key) {
            Some(Value::Array(items)) if items.len() <= MAX_ALLOWED_HWIDS => items,
            Some(Value::Array(_)) => {
                self.fail(
                    key,
                    &format!("must contain at most {MAX_ALLOWED_HWIDS} items"),
                );
                return None;
            }
            _ => {
                self.fail(key, "is required and must be an array");
                return None;
            }
        };
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            match item.as_str() {
                Some(h) if is_valid_hwid(h) => out.push(h.to_owned()),
                _ => self.fail(
                    &format!("{key}[{i}]"),
                    "must be 10 to 64 characters: letters, digits, '=', '-'",
                ),
            }
        }
        (out.len() == items.len()).then(|| crate::policy::access::normalize_hwids(out))
    }

    /// `shortId` and `hwid`, matched exactly (never normalised).
    pub fn identity(&mut self) -> Option<DeviceKey> {
        let short_id = self.required_str("shortId");
        let hwid = self.required_str("hwid");
        if let Some(s) = &short_id
            && !is_valid_short_id(s)
        {
            self.fail(
                "shortId",
                "must be 1 to 128 characters: letters, digits, '-', '_', '.', '~'",
            );
            return None;
        }
        if let Some(h) = &hwid
            && !is_valid_hwid(h)
        {
            self.fail(
                "hwid",
                "must be 10 to 64 characters: letters, digits, '=', '-'",
            );
            return None;
        }
        Some(DeviceKey::new(short_id?, hwid?))
    }

    /// An optional internal reason.
    pub fn reason(&mut self) -> Option<String> {
        let reason = self.optional_str("reason")?;
        if reason.chars().count() > MAX_REASON_CHARS {
            self.fail(
                "reason",
                &format!("must be at most {MAX_REASON_CHARS} characters"),
            );
        }
        if reason.chars().any(|c| c.is_control() && c != '\n') {
            self.fail("reason", "must not contain control characters");
        }
        Some(reason)
    }

    /// An optional RFC 3339 timestamp strictly after `now`.
    pub fn future_timestamp(&mut self, key: &str, now: Timestamp) -> Option<Timestamp> {
        let t = self.timestamp(key)?;
        if t <= now {
            self.fail(key, "must be in the future");
            return None;
        }
        Some(t)
    }

    /// An optional RFC 3339 timestamp, at the precision PostgreSQL stores.
    pub fn timestamp(&mut self, key: &str) -> Option<Timestamp> {
        let text = self.optional_str(key)?;
        match text.parse::<Timestamp>() {
            Ok(t) => Some(crate::auth::service::db_now(t)),
            Err(_) => {
                self.fail(key, "must be an RFC 3339 timestamp with an offset");
                None
            }
        }
    }
}

/// Decoded query-string pairs (`+` is a space, `%XX` escapes are decoded).
pub fn query_pairs(query: Option<&str>) -> Vec<(String, String)> {
    let decode = |s: &str| {
        percent_encoding::percent_decode_str(&s.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned()
    };
    query
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_must_be_objects() {
        assert!(object(&Bytes::from_static(b"{}"), false).is_ok());
        assert!(object(&Bytes::from_static(b""), true).unwrap().is_empty());
        assert_eq!(
            object(&Bytes::from_static(b""), false).unwrap_err().code,
            "invalid_json"
        );
        assert_eq!(
            object(&Bytes::from_static(b"[1]"), false).unwrap_err().code,
            "invalid_body"
        );
    }

    #[test]
    fn identity_and_fields_are_validated_without_echoing_values() {
        let obj = serde_json::json!({"shortId": "a/b", "hwid": "secret-hwid-value", "x": 1});
        let mut issues = Vec::new();
        let mut f = Fields::new(obj.as_object().unwrap(), "items[0].", &mut issues);
        f.only(&["shortId", "hwid"]);
        assert!(f.identity().is_none());
        let fields: Vec<&str> = issues.iter().map(|i| i.field.as_str()).collect();
        assert_eq!(fields, ["items[0].x", "items[0].shortId"]);
        assert!(issues.iter().all(|i| !i.message.contains("secret")));
    }

    #[test]
    fn timestamps_must_be_future_rfc3339() {
        let now: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
        let obj = serde_json::json!({"a": "2026-01-01T01:00:00+01:00", "b": "2027-01-01T00:00:00Z", "c": "tomorrow"});
        let mut issues = Vec::new();
        let mut f = Fields::new(obj.as_object().unwrap(), "", &mut issues);
        assert!(f.future_timestamp("a", now).is_none());
        assert!(f.future_timestamp("b", now).is_some());
        assert!(f.future_timestamp("c", now).is_none());
        assert!(f.future_timestamp("missing", now).is_none());
        assert_eq!(issues.len(), 2);
    }

    #[test]
    fn query_decoding() {
        assert_eq!(
            query_pairs(Some("limit=5&shortId=a%2Db&cursor=")),
            vec![
                ("limit".into(), "5".into()),
                ("shortId".into(), "a-b".into()),
                ("cursor".into(), String::new())
            ]
        );
    }
}
