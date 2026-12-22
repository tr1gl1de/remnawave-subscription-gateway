# Compatibility

> **No client has been tested on a real device yet.** Every device row below is `NOT TESTED` until someone records the full device run (see [Device test checklist](#device-test-checklist)). The gateway has also **not been run against a real Remnawave installation**: the Remnawave behaviour below was read from its source, and automated tests use a mock subscription page.

## Status legend

| Status | Meaning |
|---|---|
| VERIFIED | Confirmed by an automated parser or core test in this repository. |
| DOCUMENTED | Stated in vendor documentation. Not confirmed on a device. |
| NOT TESTED | No real-device run yet. |
| NOT VERIFIED | Behaviour is assumed by the gateway but neither tested nor documented. |

### Device test checklist

A device row may move from NOT TESTED only after someone records:

| Step | Record |
|---|---|
| 1 | App name, app version, OS version |
| 2 | Initial import of the subscription |
| 3 | Block: device receives placeholders only |
| 4 | Manual refresh while blocked |
| 5 | Automatic refresh while blocked |
| 6 | Old nodes removed from the app |
| 7 | Placeholders shown in the app |
| 8 | Refresh while VPN is active |
| 9 | Unblock |
| 10 | Real nodes restored after refresh |
| 11 | Warning cleared |

### Operational limits

- The gateway cannot revoke exported credentials.
- The gateway cannot terminate active tunnels.
- A block takes effect only on the next subscription refresh.
- HWID is client-reported. It is not authentication.

## Remnawave

Source: [remnawave/subscription-page](https://github.com/remnawave/subscription-page) commit `9045728e6e197a2581c6da40f4f92b170a8bad53` (backend v8.0.1) and [remnawave/backend](https://github.com/remnawave/backend) commit `6853666801d6d1925b6aec55824106100485777a` (v3.4.11), read 2026-12-06.

| Topic | Behaviour |
|---|---|
| Routes | `GET /:shortUuid` and `GET /:shortUuid/:clientType` |
| Path prefix | Optional global prefix `CUSTOM_SUB_PREFIX`. Mirror it with the gateway `SUBSCRIPTION_PATH_PREFIX`. |
| Client types | `stash`, `singbox`, `mihomo`, `json`, `v2ray-json`, `clash` |
| Browser requests | Detected by User-Agent keywords: `Mozilla`, `Chrome`, `Safari`, `Firefox`, `Opera`, `Edge`, `TelegramBot`, `WhatsApp`, `facebookexternalhit`, `SteamChat`. Browsers receive the HTML page. The gateway passes browser requests through unchanged, except for a [locked](api/index.md#access-policies) subscription. |
| Browser page content | The HTML embeds the subscription data (`panelData`), including the subscription URL. The connection keys (`links`, `ssConfLinks`) are in it when the page config has `showConnectionKeys` enabled, and are removed otherwise. The gateway cannot see that setting, so for a locked subscription outside its enrollment window browsers get the gateway's own page instead. |
| Upstream error | The subscription page destroys the socket. No HTTP response is sent. |
| Legacy Marzban links | Resolved by the subscription page. The gateway keys blocks and access policies by the path token exactly as received, so a legacy link of the same user is a different subscription to it and is not locked. |
| HWID header | `x-hwid`. Format `^[a-zA-Z0-9=-]{10,64}$` since panel v3.0.0. Otherwise Remnawave ignores it. The gateway default `MALFORMED_HWID_POLICY=passthrough` mirrors this; a locked subscription refuses such requests with either value. |
| Other device headers | `x-device-os`, `x-ver-os`, `x-device-model` |
| Remnawave HWID-limit headers | `x-hwid-active`, `x-hwid-not-supported`, `x-hwid-max-devices-reached`, `x-hwid-limit`. The gateway never emits them on blocks. OneXray may keep old nodes on recognized HWID errors. |

## Format selection

The gateway selects the response format from the path suffix. With no suffix, it uses User-Agent rules.

| Path suffix or User-Agent rule | Format |
|---|---|
| `/json`, `/v2ray-json` | Xray JSON (array of full configs) |
| `/mihomo`, `/clash`, `/stash` | Mihomo YAML |
| `/singbox` | sing-box JSON |
| No suffix, User-Agent matches `^(?:flclash\|rabbit\|flowvy\|murge\|mihomo\|prizrak-box\|koala-clash\|clash(?:-verge\|-nyanpasu\|x meta\|[-.]?meta))` (case-insensitive) | Mihomo YAML |
| No suffix, User-Agent matches `^stash` | Mihomo YAML |
| No suffix, User-Agent matches `^sfa\|sfi\|sfm\|sft\|karing\|singbox` | sing-box JSON |
| No suffix, User-Agent matches `^clash` | Mihomo YAML |
| No suffix, no rule matches | Base64 (Remnawave `XRAY_BASE64`) |

The no-suffix rules mirror the Remnawave default response rules (SRR v1).

> **Custom SRR rules.** If your panel uses custom SRR rules, configure equivalent gateway rules with [`CLIENT_FORMAT_RULES`](configure/environment.md#client-format-rules); they are checked before the built-in rules above, and a path suffix still wins. Otherwise a blocked device may receive a format its app cannot parse. This never leaks real nodes, but the client may keep its old nodes.

## Placeholder validation (VERIFIED)

Golden fixtures in `tests/fixtures/placeholders` were accepted by real cores on 2026-12-06.

| Core | Version | Command | Result |
|---|---|---|---|
| Mihomo Meta | v1.19.34 | `mihomo -t` | `configuration file ... test is successful` |
| Xray | 26.11.9 | `xray run -test` | `Configuration OK.` |
| sing-box | 1.14.6 | `sing-box check` | Exit 0 |

Placeholder conventions:

- UUIDs are synthetic: `00000000-0000-4000-8000-00000000000N`.
- Host is `blocked.invalid` (RFC 2606 reserved).
- The Mihomo placeholder profile routes traffic `DIRECT` (`MATCH,DIRECT`). The app can still refresh and reach support.

## Client headers

| Header | Happ | INCY | OneXray | Gateway behaviour |
|---|---|---|---|---|
| `announce` | DOCUMENTED: plain or `base64:` prefix, max 200 chars | DOCUMENTED: base64 supported, up to 200 chars, 5 lines | Not documented | Always sends `base64:` + Base64(UTF-8). |
| `announce-url` | Not listed | DOCUMENTED | Not documented | Sent when `announce.url` is set. |
| `support-url` | DOCUMENTED | DOCUMENTED | Not documented | Sent only when `supportUrl` is non-null (default `null`). |
| `profile-update-interval` | DOCUMENTED (hours) | DOCUMENTED (hours) | Not documented | Sent only when configured. |
| `sub-info-color`, `sub-info-text`, `sub-info-button-text`, `sub-info-button-link` | DOCUMENTED, but requires a Happ Provider ID. Header encoding for `sub-info-*` is not documented. | Not listed | Not documented | Text values use a `base64:` prefix: NOT VERIFIED. Sent only to Happ User-Agents when `clients.happ.infoEnabled` is set. |
| `profile-description` | Not listed | DOCUMENTED (base64 supported) | Not documented | Sent only to INCY User-Agents. |
| `profile-title` | Not listed | Not listed | Not documented | Not altered by the gateway. |
| `subscription-userinfo` | Not listed | Not listed | Not documented | Not sent on blocks. |
| `Cache-Control`, `Pragma`, `Expires` | Not listed | Not listed | Not documented | `no-store` on all responses. |
| `X-Device-Blocked` | Not listed | Not listed | Not documented | Optional `true` on blocks. |
| `ETag`, `Last-Modified`, `304` | Not listed | Not listed | Not documented | Never sent on blocks. |
| `If-None-Match`, `If-Modified-Since` | Not listed | Not listed | Not documented | Stripped on evaluated refreshes, so unblock restores real nodes on the next refresh. |

## Client matrix

All device columns are NOT TESTED.

| Client | Detected by | Format | HWID sent | Device test |
|---|---|---|---|---|
| Happ | User-Agent contains `happ` | Base64 (default) | Per Happ docs | NOT TESTED |
| INCY | User-Agent `INCY/<version>/<platform>` | Base64 | Per INCY docs | NOT TESTED |
| OneXray | User-Agent `v2rayN/<ver> <full UA>` | Base64 support NOT VERIFIED (not stated in its docs). Does not support sing-box JSON. | Optional, off by default, sent as `x-hwid` | NOT TESTED |
| Mihomo-based GUIs (FlClash, Clash Verge, etc.) | Mihomo rules in the format table | Mihomo YAML | Depends on the GUI app, not the core | NOT TESTED |
| Stash | `^stash` or `/stash` | Mihomo YAML | Per Stash app | NOT TESTED |
| sing-box apps (SFA, SFI, SFM, SFT, Karing) | `^sfa\|sfi\|sfm\|sft\|karing\|singbox` | sing-box JSON | Per app | NOT TESTED |

## Sources

- https://docs.rw/learn-en/routing-rules/
- https://docs.rw/features/hwid-device-limit
- https://www.happ.su/main/ru/dev-docs/app-management
- https://docs.incy.cc/subscription-format/
- https://onexray.com/docs/servers/subscriptions/
- https://wiki.metacubex.one/en/config/proxies/vless/
- https://github.com/remnawave/subscription-page
- https://github.com/remnawave/backend
