# TLS для имени хоста управления

Шлюз никогда не выпускает и не терминирует TLS. Это делает Nginx с сертификатами Certbot. Прежде чем переключать Nginx, определите, какой сценарий вам подходит.

```text
certbot certificates
  covers gateway-api.example.com?
    yes -> reuse it (scenario A), no new issuance
    no  -> port 80 free and publicly reachable?  -> standalone (B)
           port 80 held by Nginx                 -> webroot (C)
           no HTTP, or wildcard wanted           -> DNS-01 (D)
```

## A. Проверьте существующие сертификаты

```bash
certbot certificates
openssl x509 -in /etc/letsencrypt/live/example.com/fullchain.pem -noout -checkhost gateway-api.example.com -enddate
```

`example.com` + `*.example.com` покрывает `gateway-api.example.com`, но не вложенные имена (`a.b.example.com`) и не посторонние имена. Ожидайте `Host gateway-api.example.com does match certificate`. Также проверьте, что именно отдаётся:

```bash
openssl s_client -connect 127.0.0.1:443 -servername gateway-api.example.com </dev/null 2>/dev/null \
  | openssl x509 -noout -subject -enddate
```

Каждому постороннему имени хоста нужен сертификат, SAN которого его покрывает, либо собственный блок `server` со своим сертификатом.

## Если имя не покрыто

Проверьте, кто занимает порт 80, и что DNS-записи A/AAAA верны:

```bash
ss -ltnp 'sport = :80'
```

| Сценарий | Когда | Команда |
|---|---|---|
| B. Standalone HTTP-01 | Порт 80 свободен, доступен публично | `certbot certonly --standalone -d gateway-api.example.com` |
| C. Webroot HTTP-01 | Порт 80 занят Nginx | `certbot certonly --webroot -w /var/www/certbot -d gateway-api.example.com` |
| D. DNS-01 | Нет доступа по HTTP или нужен wildcard | `certbot certonly --dns-<provider> --dns-<provider>-credentials /root/.secrets/<provider>.ini -d gateway-api.example.com` |

Для C предоставьте `/var/www/certbot` контейнеру Nginx и добавьте в сервер на порту 80:

```nginx
location ^~ /.well-known/acme-challenge/ { root /var/www/certbot; }
```

Для D установите плагин провайдера, соответствующий вашему методу Certbot (проверьте через `certbot plugins`), используйте DNS-токен с правами только на нужную зону, храните файл с учётными данными с правами `600` и никогда не коммитьте его. Не меняйте существующую конфигурацию продления без необходимости.

## Монтирование в Nginx

Монтируйте только нужные каталоги `live` и `archive` сертификата, сохраняя оба, чтобы символические ссылки в `live` разрешались. Не монтируйте отдельные цели символических ссылок.

```yaml
    volumes:
      - /etc/letsencrypt/live/example.com:/etc/letsencrypt/live/example.com:ro
      - /etc/letsencrypt/archive/example.com:/etc/letsencrypt/archive/example.com:ro
```

Для новой линии сертификатов нужна собственная пара монтирований. Монтирование отдельных файлов может продолжать указывать на старый inode после продления; монтирование каталогов этого избегает.

## Перезагрузка после продления

Nginx читает сертификаты при перезагрузке. Добавьте deploy-хук:

```bash
cat >/etc/letsencrypt/renewal-hooks/deploy/reload-nginx.sh <<'EOF'
#!/bin/sh
docker exec remnawave-nginx nginx -t && docker exec remnawave-nginx nginx -s reload
EOF
chmod +x /etc/letsencrypt/renewal-hooks/deploy/reload-nginx.sh
```

## Проверьте продление

```bash
systemctl list-timers | grep -i certbot     # or: crontab -l
certbot renew --dry-run
```

После реального продления убедитесь, что отдаваемый сертификат изменился (команда `openssl s_client` выше), и проверьте `-enddate`.
