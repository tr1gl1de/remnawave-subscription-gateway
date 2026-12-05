# TLS for the management hostname

The gateway never issues or terminates TLS. Nginx does, using Certbot certificates. Decide which scenario applies before switching Nginx.

```text
certbot certificates
  covers gateway-api.example.com?
    yes -> reuse it (scenario A), no new issuance
    no  -> port 80 free and publicly reachable?  -> standalone (B)
           port 80 held by Nginx                 -> webroot (C)
           no HTTP, or wildcard wanted           -> DNS-01 (D)
```

## A. Check existing certificates

```bash
certbot certificates
openssl x509 -in /etc/letsencrypt/live/example.com/fullchain.pem -noout -checkhost gateway-api.example.com -enddate
```

`example.com` + `*.example.com` covers `gateway-api.example.com`, but not nested (`a.b.example.com`) or unrelated names. Expect `Host gateway-api.example.com does match certificate`. Also verify what is served:

```bash
openssl s_client -connect 127.0.0.1:443 -servername gateway-api.example.com </dev/null 2>/dev/null \
  | openssl x509 -noout -subject -enddate
```

Each unrelated hostname needs a certificate whose SAN covers it, or its own `server` block with its own certificate.

## If not covered

Check who holds port 80 and that DNS A/AAAA records are correct:

```bash
ss -ltnp 'sport = :80'
```

| Scenario | When | Command |
|---|---|---|
| B. Standalone HTTP-01 | Port 80 free, publicly reachable | `certbot certonly --standalone -d gateway-api.example.com` |
| C. Webroot HTTP-01 | Nginx owns port 80 | `certbot certonly --webroot -w /var/www/certbot -d gateway-api.example.com` |
| D. DNS-01 | No HTTP access, or wildcard | `certbot certonly --dns-<provider> --dns-<provider>-credentials /root/.secrets/<provider>.ini -d gateway-api.example.com` |

For C, share `/var/www/certbot` with the Nginx container and add to the port-80 server:

```nginx
location ^~ /.well-known/acme-challenge/ { root /var/www/certbot; }
```

For D, install the provider plugin matching your Certbot method (verify with `certbot plugins`), use a DNS token scoped to the zone, store the credentials file with mode `600` and never commit it. Do not change existing renewal configuration unless required.

## Mount into Nginx

Mount only the needed `live` and `archive` directories of the certificate, keeping both so the `live` symlinks resolve. Do not mount individual symlink targets.

```yaml
    volumes:
      - /etc/letsencrypt/live/example.com:/etc/letsencrypt/live/example.com:ro
      - /etc/letsencrypt/archive/example.com:/etc/letsencrypt/archive/example.com:ro
```

A new certificate lineage needs its own pair of mounts. Single-file bind mounts can keep pointing at the old inode after renewal; directory mounts avoid this.

## Reload after renewal

Nginx reads certificates at reload. Add a deploy hook:

```bash
cat >/etc/letsencrypt/renewal-hooks/deploy/reload-nginx.sh <<'EOF'
#!/bin/sh
docker exec remnawave-nginx nginx -t && docker exec remnawave-nginx nginx -s reload
EOF
chmod +x /etc/letsencrypt/renewal-hooks/deploy/reload-nginx.sh
```

## Verify renewal

```bash
systemctl list-timers | grep -i certbot     # or: crontab -l
certbot renew --dry-run
```

After a real renewal, confirm the served certificate changed (`openssl s_client` command above) and check `-enddate`.
