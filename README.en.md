# Remnawave Subscription Gateway

Русский: [README.md](README.md)

A self-hosted gateway in front of the [Remnawave](https://docs.rw) subscription page. It proxies subscription requests transparently and, for devices you block by exact `(shortId, HWID)`, answers with a valid placeholder subscription (HTTP 200) instead of the real nodes. A separate HTTPS management API controls the blocks. Built on the official [Laravel for Rust](https://laravel.com/rust/docs/installation) framework.

Documentation: [site](https://tr1gl1de.github.io/remnawave-subscription-gateway/en/) · [API reference (OpenAPI)](https://tr1gl1de.github.io/remnawave-subscription-gateway/openapi/) · [wiki](https://github.com/tr1gl1de/remnawave-subscription-gateway/wiki). The site and wiki follow the `dev` branch.

## What it is not

- It does **not** revoke access at device level. A block replaces the nodes the client receives on its next subscription refresh. Already exported credentials keep working and active tunnels are not terminated.
- HWID is **client-reported**, not cryptographic device authentication. A modified client can send any value.
- It is not a billing system, a multi-panel router, an abuse detector or a UI.
- Fail-open is the default: during a storage outage requests are proxied unblocked. See [outage policy](docs/configure/outage-policy.en.md).

## Quickstart

Install from the release bundle (Docker Compose, no Rust toolchain or clone needed) following [docs/install/docker-compose.en.md](docs/install/docker-compose.en.md).

## Links

| Topic | Where |
|---|---|
| Install | [Quickstart](docs/quickstart.en.md) |
| Remnawave and Nginx integration | [docs/integrate/remnawave.en.md](docs/integrate/remnawave.en.md), [docs/integrate/tls.en.md](docs/integrate/tls.en.md) |
| Environment variables | [docs/configure/environment.en.md](docs/configure/environment.en.md) |
| Management API | [docs/api/index.en.md](docs/api/index.en.md) |
| Tested versions | [docs/compatibility.en.md](docs/compatibility.en.md) |
| Operations | [docs/operate/health.en.md](docs/operate/health.en.md) |
| Contributing | [CONTRIBUTING.md](CONTRIBUTING.md) |
| Security policy | [SECURITY.md](SECURITY.md) |
| Changelog | [CHANGELOG.md](CHANGELOG.md) |

## License

No license is granted: the source is published for reference, all rights reserved by the owner.
