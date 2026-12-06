# Remnawave Subscription Gateway

A self-hosted gateway in front of the [Remnawave](https://docs.rw) subscription page. It proxies subscription requests transparently and, for devices you block by exact `(shortId, HWID)`, answers with a valid placeholder subscription (HTTP 200) instead of the real nodes. A separate HTTPS management API controls the blocks. Built on the official [Laravel for Rust](https://laravel.com/rust/docs/installation) framework.

## What it is not

- It does **not** revoke access at device level. A block replaces the nodes the client receives on its next subscription refresh. Already exported credentials keep working and active tunnels are not terminated.
- HWID is **client-reported**, not cryptographic device authentication. A modified client can send any value.
- It is not a billing system, a multi-panel router, an abuse detector or a UI.
- Fail-open is the default: during a storage outage requests are proxied unblocked. See [outage policy](docs/configure/outage-policy.md).

## Quickstart

Install from the release bundle (Docker Compose, no Rust toolchain or clone needed) following [docs/quickstart.md](docs/quickstart.md).

## Links

| Topic | Where |
|---|---|
| Install | [Quickstart](docs/quickstart.md) |
| Remnawave and Nginx integration | [docs/integrate/remnawave.md](docs/integrate/remnawave.md), [docs/integrate/tls.md](docs/integrate/tls.md) |
| Environment variables | [docs/configure/environment.md](docs/configure/environment.md) |
| Management API | [docs/api/index.md](docs/api/index.md) |
| Tested versions | [docs/compatibility.md](docs/compatibility.md) |
| Operations | [docs/operate/health.md](docs/operate/health.md) |
| Contributing | [CONTRIBUTING.md](CONTRIBUTING.md) |
| Security policy | [SECURITY.md](SECURITY.md) |
| Changelog | [CHANGELOG.md](CHANGELOG.md) |

## License

No license is granted: the source is published for reference, all rights reserved by the owner.
