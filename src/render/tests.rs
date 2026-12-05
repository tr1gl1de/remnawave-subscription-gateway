use super::*;
use crate::settings::{builtin_defaults, resolve_with_defaults};

fn all_formats() -> [Format; 5] {
    [
        Format::Base64,
        Format::Raw,
        Format::XrayJson,
        Format::Mihomo,
        Format::Singbox,
    ]
}

#[test]
fn base64_decodes_to_placeholder_uris_only() {
    let r = render(
        &builtin_defaults(),
        Format::Base64,
        ClientFamily::Other,
        RenderOptions::default(),
    )
    .unwrap();
    let decoded = String::from_utf8(STANDARD.decode(&r.body).unwrap()).unwrap();
    let lines: Vec<&str> = decoded.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[0],
        "vless://00000000-0000-4000-8000-000000000001@blocked.invalid:443?encryption=none&security=none&type=tcp#%D0%A3%D1%81%D1%82%D1%80%D0%BE%D0%B9%D1%81%D1%82%D0%B2%D0%BE%20%D0%B7%D0%B0%D0%B1%D0%BB%D0%BE%D0%BA%D0%B8%D1%80%D0%BE%D0%B2%D0%B0%D0%BD%D0%BE"
    );
    for l in lines {
        assert!(l.starts_with("vless://00000000-0000-4000-8000-"));
        assert!(l.contains("@blocked.invalid:443"));
    }
}

#[test]
fn every_format_is_parseable_and_contains_no_real_hosts() {
    let s = builtin_defaults();
    for f in all_formats() {
        let r = render(&s, f, ClientFamily::Other, RenderOptions::default()).unwrap();
        let text = String::from_utf8(r.body.to_vec()).unwrap();
        match f {
            Format::XrayJson => {
                let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                let arr = v.as_array().unwrap();
                assert_eq!(arr.len(), 3);
                assert_eq!(arr[0]["remarks"], "Устройство заблокировано");
                assert_eq!(
                    arr[0]["outbounds"][0]["settings"]["vnext"][0]["address"],
                    PLACEHOLDER_HOST
                );
            }
            Format::Singbox => {
                let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(v["route"]["final"], "direct");
            }
            Format::Mihomo => {
                let v: serde_json::Value = serde_norway::from_str(&text).unwrap();
                let proxies = v["proxies"].as_array().unwrap();
                assert_eq!(proxies.len(), 3);
                assert!(proxies.iter().all(|p| p["server"] == PLACEHOLDER_HOST));
                // Every group member exists as a proxy.
                let names: Vec<&str> = proxies
                    .iter()
                    .map(|p| p["name"].as_str().unwrap())
                    .collect();
                for m in v["proxy-groups"][0]["proxies"].as_array().unwrap() {
                    assert!(names.contains(&m.as_str().unwrap()));
                }
                assert_eq!(v["rules"][0], "MATCH,DIRECT");
            }
            Format::Base64 | Format::Raw => {}
        }
        // Only the reserved host appears anywhere a host could appear.
        let decoded = if f == Format::Base64 {
            String::from_utf8(STANDARD.decode(&r.body).unwrap()).unwrap()
        } else {
            text
        };
        for word in decoded.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-')) {
            if word.contains('.')
                && word.chars().any(|c| c.is_ascii_alphabetic())
                && word.ends_with(char::is_alphabetic)
            {
                assert!(
                    word == PLACEHOLDER_HOST || word.ends_with(".invalid") || word == "127.0.0.1",
                    "unexpected host-like token {word} in {f:?}"
                );
            }
        }
    }
}

#[test]
fn headers_are_safe_and_cache_disabled() {
    let s = resolve_with_defaults(
        &serde_json::json!({"supportUrl": "https://support.example.com", "profileUpdateInterval": 1}),
        None,
    )
    .unwrap();
    let r = render(
        &s,
        Format::Base64,
        ClientFamily::Other,
        RenderOptions::default(),
    )
    .unwrap();
    assert_eq!(
        r.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(r.header("x-device-blocked"), Some("true"));
    assert_eq!(r.header("support-url"), Some("https://support.example.com"));
    assert_eq!(r.header("profile-update-interval"), Some("1"));
    let announce = r.header("announce").unwrap();
    assert!(announce.starts_with("base64:"));
    assert_eq!(
        STANDARD.decode(&announce[7..]).unwrap(),
        s.announce.text.as_bytes()
    );
    for (name, value) in &r.headers {
        assert!(
            laravel::axum::http::HeaderValue::from_str(value).is_ok(),
            "{name} not a valid header value"
        );
        assert!(
            ![
                "etag",
                "last-modified",
                "content-encoding",
                "content-length",
                "x-hwid-limit",
                "x-hwid-max-devices-reached",
                "x-hwid-not-supported"
            ]
            .contains(name)
        );
    }
}

#[test]
fn null_support_fields_emit_no_headers() {
    let r = render(
        &builtin_defaults(),
        Format::Base64,
        ClientFamily::Happ,
        RenderOptions {
            blocked_marker_header: false,
        },
    )
    .unwrap();
    assert_eq!(r.header("support-url"), None);
    assert_eq!(r.header("announce-url"), None);
    assert_eq!(r.header("sub-info-button-link"), None);
    assert_eq!(r.header("x-device-blocked"), None);
}

#[test]
fn client_specific_headers_only_for_that_client() {
    let s = resolve_with_defaults(
        &serde_json::json!({
            "supportUrl": "https://support.example.com",
            "clients": {
                "happ": {"infoEnabled": true, "infoText": "Заблокировано", "buttonText": "Поддержка"},
                "incy": {"profileDescription": "Описание"}
            }
        }),
        None,
    )
    .unwrap();
    let happ = render(
        &s,
        Format::Base64,
        ClientFamily::Happ,
        RenderOptions::default(),
    )
    .unwrap();
    assert_eq!(happ.header("sub-info-color"), Some("red"));
    assert_eq!(
        happ.header("sub-info-button-link"),
        Some("https://support.example.com")
    );
    assert_eq!(happ.header("profile-description"), None);
    let incy = render(
        &s,
        Format::Base64,
        ClientFamily::Incy,
        RenderOptions::default(),
    )
    .unwrap();
    assert!(
        incy.header("profile-description")
            .unwrap()
            .starts_with("base64:")
    );
    assert_eq!(incy.header("sub-info-text"), None);
    let other = render(
        &s,
        Format::Base64,
        ClientFamily::Other,
        RenderOptions::default(),
    )
    .unwrap();
    assert_eq!(other.header("sub-info-text"), None);
}

#[test]
fn rendering_is_deterministic() {
    let s = builtin_defaults();
    for f in all_formats() {
        assert_eq!(
            render(&s, f, ClientFamily::Other, RenderOptions::default()).unwrap(),
            render(&s, f, ClientFamily::Other, RenderOptions::default()).unwrap()
        );
    }
}

#[test]
fn golden_fixtures_match() {
    // Regenerate with: UPDATE_FIXTURES=1 cargo test --lib golden_fixtures_match
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/placeholders");
    let s = builtin_defaults();
    for (f, file) in [
        (Format::Base64, "base64.txt"),
        (Format::Raw, "raw.txt"),
        (Format::XrayJson, "xray.json"),
        (Format::Mihomo, "mihomo.yaml"),
        (Format::Singbox, "singbox.json"),
    ] {
        let body = render(&s, f, ClientFamily::Other, RenderOptions::default())
            .unwrap()
            .body;
        let path = dir.join(file);
        if std::env::var_os("UPDATE_FIXTURES").is_some() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, &body).unwrap();
        }
        let expected =
            std::fs::read(&path).unwrap_or_else(|_| panic!("missing fixture {}", path.display()));
        assert_eq!(body.as_ref(), expected.as_slice(), "fixture {file} differs");
    }
}
