# Security policy

## Reporting a vulnerability

Report privately through GitHub security advisories: use the **Security** tab of this repository, then **Report a vulnerability**. Do not open public issues for vulnerabilities. Include affected version or image tag, impact, and reproduction steps using synthetic data.

You can expect an acknowledgement and a coordinated fix and disclosure timeline; no response-time guarantee is made for this community project.

## Supported versions

No stable release exists yet. Until `0.1.0` is published, fixes land on the `dev` branch and in the `dev` image only. After that, the latest stable release receives security fixes.

## Scope

In scope: the gateway binary and container image, the management API and its token lifecycle, the subscription proxy path (header handling, SSRF, request smuggling), the placeholder renderers, and the shipped deployment examples.

Out of scope: Remnawave itself, Nginx or TLS setups you operate, and the fact that HWID is client-reported (this is a documented limitation, not a vulnerability).

## Secrets handling

- The management token is shown once, stored only as a SHA-256 digest, and compared in constant time.
- Tokens, HWIDs, raw paths and query strings are never logged. Do not paste them into issues.
- `MANAGEMENT_API_TOKEN` only bootstraps an empty installation; remove it from `.env` afterwards.
- This repository contains no real credentials. If you find one, report it as a vulnerability.

## Exposure

- Only `/api/v1/` of the management listener is meant to be reachable from outside, through Nginx with TLS. `/healthz`, `/readyz`, `/metrics` and the framework's own `/_workflow/resume` route are on the same listener; the Compose file publishes it on loopback only and the Nginx examples proxy only `/api/v1/`. Keep it that way.
- In production the management listener rejects `Host` values other than loopback, `APP_URL`'s host and `MANAGEMENT_TRUSTED_HOSTS`. Rate limiting is left to Nginx.
- The subscription listener has no management routes; every path there is proxied to the configured upstream only.
