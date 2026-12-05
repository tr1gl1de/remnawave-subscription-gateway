//! Placeholder subscription renderers. Output contains only synthetic UUIDs and the reserved
//! `.invalid` host: never real credentials, hosts or providers.

pub mod resolver;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::axum::body::Bytes;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

use crate::settings::ResponseSettings;
pub use resolver::{ClientFamily, Format, Resolver};

/// Reserved by RFC 2606: never resolves.
pub const PLACEHOLDER_HOST: &str = "blocked.invalid";

/// Name of the Mihomo selector group; must not collide with a proxy name.
pub const MIHOMO_GROUP: &str = "Proxy";

/// Characters left unescaped in a URI fragment label.
const FRAGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    pub headers: Vec<(&'static str, String)>,
    pub body: Bytes,
}

impl Rendered {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    pub blocked_marker_header: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            blocked_marker_header: true,
        }
    }
}

/// Deterministic synthetic UUID for placeholder `index` (0-based).
pub fn placeholder_uuid(index: usize) -> String {
    format!("00000000-0000-4000-8000-{:012x}", index + 1)
}

pub fn vless_uri(index: usize, label: &str) -> String {
    format!(
        "vless://{}@{PLACEHOLDER_HOST}:443?encryption=none&security=none&type=tcp#{}",
        placeholder_uuid(index),
        utf8_percent_encode(label, FRAGMENT)
    )
}

fn uri_list(s: &ResponseSettings) -> String {
    s.placeholder_hosts
        .iter()
        .enumerate()
        .map(|(i, l)| vless_uri(i, l))
        .collect::<Vec<_>>()
        .join("\n")
}

fn b64_header(text: &str) -> String {
    format!("base64:{}", STANDARD.encode(text.as_bytes()))
}

fn xray_config(index: usize, label: &str) -> Value {
    json!({
        "remarks": label,
        "log": { "loglevel": "warning" },
        "inbounds": [
            { "tag": "socks", "listen": "127.0.0.1", "port": 10808, "protocol": "socks", "settings": { "udp": true } },
            { "tag": "http", "listen": "127.0.0.1", "port": 10809, "protocol": "http" }
        ],
        "outbounds": [
            {
                "tag": "proxy",
                "protocol": "vless",
                "settings": { "vnext": [ { "address": PLACEHOLDER_HOST, "port": 443,
                    "users": [ { "id": placeholder_uuid(index), "encryption": "none" } ] } ] },
                "streamSettings": { "network": "tcp", "security": "none" }
            },
            { "tag": "direct", "protocol": "freedom" },
            { "tag": "block", "protocol": "blackhole" }
        ]
    })
}

fn mihomo_profile(s: &ResponseSettings) -> Value {
    let names: Vec<&str> = s.placeholder_hosts.iter().map(String::as_str).collect();
    let proxies: Vec<Value> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            json!({
                "name": name, "type": "vless", "server": PLACEHOLDER_HOST, "port": 443,
                "uuid": placeholder_uuid(i), "network": "tcp", "tls": false, "udp": false
            })
        })
        .collect();
    // Traffic goes DIRECT so the app keeps working and can refresh; the placeholders only inform.
    json!({
        "mixed-port": 7890,
        "allow-lan": false,
        "mode": "rule",
        "log-level": "warning",
        "proxies": proxies,
        "proxy-groups": [ { "name": MIHOMO_GROUP, "type": "select", "proxies": names } ],
        "rules": [ "MATCH,DIRECT" ]
    })
}

fn singbox_config(s: &ResponseSettings) -> Value {
    let mut outbounds: Vec<Value> = s
        .placeholder_hosts
        .iter()
        .enumerate()
        .map(|(i, label)| {
            json!({ "type": "vless", "tag": label, "server": PLACEHOLDER_HOST, "server_port": 443, "uuid": placeholder_uuid(i) })
        })
        .collect();
    outbounds.push(json!({ "type": "direct", "tag": "direct" }));
    json!({ "log": { "level": "warn" }, "outbounds": outbounds, "route": { "final": "direct" } })
}

/// Render the placeholder subscription body and headers.
pub fn render(
    s: &ResponseSettings,
    format: Format,
    client: ClientFamily,
    opts: RenderOptions,
) -> Result<Rendered, String> {
    let (content_type, body): (&str, Vec<u8>) = match format {
        Format::Base64 => (
            "text/plain; charset=utf-8",
            STANDARD.encode(uri_list(s)).into_bytes(),
        ),
        Format::Raw => ("text/plain; charset=utf-8", uri_list(s).into_bytes()),
        Format::XrayJson => {
            let configs: Vec<Value> = s
                .placeholder_hosts
                .iter()
                .enumerate()
                .map(|(i, l)| xray_config(i, l))
                .collect();
            (
                "application/json; charset=utf-8",
                serde_json::to_vec_pretty(&configs).map_err(|e| e.to_string())?,
            )
        }
        Format::Mihomo => (
            "text/yaml; charset=utf-8",
            serde_norway::to_string(&mihomo_profile(s))
                .map_err(|e| e.to_string())?
                .into_bytes(),
        ),
        Format::Singbox => (
            "application/json; charset=utf-8",
            serde_json::to_vec_pretty(&singbox_config(s)).map_err(|e| e.to_string())?,
        ),
    };

    let mut headers: Vec<(&'static str, String)> = vec![
        ("content-type", content_type.to_owned()),
        (
            "cache-control",
            "no-store, no-cache, must-revalidate, max-age=0".to_owned(),
        ),
        ("pragma", "no-cache".to_owned()),
        ("expires", "0".to_owned()),
    ];
    if opts.blocked_marker_header {
        headers.push(("x-device-blocked", "true".to_owned()));
    }
    // Documented by Happ and INCY: plain text or a `base64:` prefixed UTF-8 value.
    headers.push(("announce", b64_header(&s.announce.text)));
    if let Some(u) = &s.announce.url {
        headers.push(("announce-url", u.clone()));
    }
    if let Some(u) = &s.support_url {
        headers.push(("support-url", u.clone()));
    }
    if let Some(h) = s.profile_update_interval {
        headers.push(("profile-update-interval", h.to_string()));
    }
    match client {
        ClientFamily::Happ => {
            let happ = &s.clients.happ;
            if happ.info_enabled
                && let Some(text) = &happ.info_text
            {
                let color = serde_json::to_value(happ.info_color)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned));
                headers.push(("sub-info-color", color.unwrap_or_else(|| "blue".into())));
                headers.push(("sub-info-text", b64_header(text)));
                if let Some(t) = &happ.button_text {
                    headers.push(("sub-info-button-text", b64_header(t)));
                    if let Some(u) = s.happ_button_url() {
                        headers.push(("sub-info-button-link", u.to_owned()));
                    }
                }
            }
        }
        ClientFamily::Incy => {
            if let Some(d) = &s.clients.incy.profile_description {
                headers.push(("profile-description", b64_header(d)));
            }
        }
        ClientFamily::OneXray | ClientFamily::Other => {}
    }

    Ok(Rendered {
        headers,
        body: Bytes::from(body),
    })
}

#[cfg(test)]
mod tests;
