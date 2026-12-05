# Security policy

## Reporting a vulnerability

Report privately through GitHub security advisories: use the **Security** tab of this repository, then **Report a vulnerability**. Do not open public issues for vulnerabilities. Include affected version or image tag, impact, and reproduction steps using synthetic data.

You can expect an acknowledgement and a coordinated fix and disclosure timeline; no response-time guarantee is made for this community project.

## Scope

In scope: the gateway binary and container image, the management API and its token lifecycle, the subscription proxy path (header handling, SSRF, request smuggling), the placeholder renderers, and the shipped deployment examples.

Out of scope: Remnawave itself, Nginx or TLS setups you operate, and the fact that HWID is client-reported (this is a documented limitation, not a vulnerability).

## Secrets handling

- The management token is shown once, stored only as a SHA-256 digest, and compared in constant time.
- Tokens, HWIDs, raw paths and query strings are never logged. Do not paste them into issues.
- `MANAGEMENT_API_TOKEN` only bootstraps an empty installation; remove it from `.env` afterwards.
- This repository contains no real credentials. If you find one, report it as a vulnerability.
