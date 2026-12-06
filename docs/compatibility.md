# Совместимость

> **Ни один клиент пока не проверялся на реальном устройстве.** Каждая строка с устройством ниже имеет статус `NOT TESTED`, пока кто-нибудь не запишет полный прогон на устройстве (см. [Чек-лист проверки на устройстве](#device-test-checklist)). Шлюз также **не запускался с реальной установкой Remnawave**: поведение Remnawave ниже прочитано из его исходного кода, а автоматические тесты используют мок страницы подписки.

## Обозначения статусов

Сами статусы (`VERIFIED`, `DOCUMENTED`, `NOT TESTED`, `NOT VERIFIED`) в таблицах оставлены на английском.

| Статус | Значение |
|---|---|
| VERIFIED | Подтверждено автоматическим тестом парсера или ядра в этом репозитории. |
| DOCUMENTED | Указано в документации вендора. На устройстве не подтверждено. |
| NOT TESTED | Запуска на реальном устройстве ещё не было. |
| NOT VERIFIED | Шлюз предполагает такое поведение, но оно не проверено и не описано в документации. |

### Чек-лист проверки на устройстве { #device-test-checklist }

Строку с устройством можно перевести из NOT TESTED только после того, как кто-то запишет:

| Шаг | Что записать |
|---|---|
| 1 | Название приложения, версия приложения, версия ОС |
| 2 | Первичный импорт подписки |
| 3 | Блокировка: устройство получает только заглушки |
| 4 | Ручное обновление при блокировке |
| 5 | Автоматическое обновление при блокировке |
| 6 | Старые ноды удалены из приложения |
| 7 | Заглушки отображаются в приложении |
| 8 | Обновление при активном VPN |
| 9 | Разблокировка |
| 10 | Настоящие ноды восстановлены после обновления |
| 11 | Предупреждение снято |

### Эксплуатационные ограничения

- Шлюз не может отозвать уже экспортированные учётные данные.
- Шлюз не может разорвать активные туннели.
- Блокировка вступает в силу только при следующем обновлении подписки.
- HWID сообщает клиент. Это не аутентификация.

## Remnawave

Источник: [remnawave/subscription-page](https://github.com/remnawave/subscription-page), коммит `9045728e6e197a2581c6da40f4f92b170a8bad53` (backend v8.0.1), и [remnawave/backend](https://github.com/remnawave/backend), коммит `6853666801d6d1925b6aec55824106100485777a` (v3.4.11), прочитано 2026-12-06.

| Тема | Поведение |
|---|---|
| Маршруты | `GET /:shortUuid` и `GET /:shortUuid/:clientType` |
| Префикс пути | Необязательный глобальный префикс `CUSTOM_SUB_PREFIX`. Повторите его в `SUBSCRIPTION_PATH_PREFIX` шлюза. |
| Типы клиентов | `stash`, `singbox`, `mihomo`, `json`, `v2ray-json`, `clash` |
| Запросы браузера | Определяются по ключевым словам в User-Agent: `Mozilla`, `Chrome`, `Safari`, `Firefox`, `Opera`, `Edge`, `TelegramBot`, `WhatsApp`, `facebookexternalhit`, `SteamChat`. Браузеры получают HTML-страницу. Шлюз пропускает запросы браузеров без изменений. |
| Ошибка апстрима | Страница подписки разрывает сокет. HTTP-ответ не отправляется. |
| Старые ссылки Marzban | Разрешаются страницей подписки. Шлюз ключует блокировки по токену пути ровно в том виде, в каком он получен. |
| Заголовок HWID | `x-hwid`. Формат `^[a-zA-Z0-9=-]{10,64}$` начиная с версии панели v3.0.0. Иначе Remnawave его игнорирует. Значение шлюза по умолчанию `MALFORMED_HWID_POLICY=passthrough` повторяет это поведение. |
| Другие заголовки устройства | `x-device-os`, `x-ver-os`, `x-device-model` |
| Заголовки лимита HWID в Remnawave | `x-hwid-active`, `x-hwid-not-supported`, `x-hwid-max-devices-reached`, `x-hwid-limit`. Шлюз никогда не отправляет их при блокировке. OneXray может сохранять старые ноды при распознанных ошибках HWID. |

## Выбор формата { #format-selection }

Шлюз выбирает формат ответа по суффиксу пути. Если суффикса нет, используются правила по User-Agent.

| Суффикс пути или правило по User-Agent | Формат |
|---|---|
| `/json`, `/v2ray-json` | Xray JSON (массив полных конфигураций) |
| `/mihomo`, `/clash`, `/stash` | Mihomo YAML |
| `/singbox` | sing-box JSON |
| Нет суффикса, User-Agent соответствует `^(?:flclash\|rabbit\|flowvy\|murge\|mihomo\|prizrak-box\|koala-clash\|clash(?:-verge\|-nyanpasu\|x meta\|[-.]?meta))` (без учёта регистра) | Mihomo YAML |
| Нет суффикса, User-Agent соответствует `^stash` | Mihomo YAML |
| Нет суффикса, User-Agent соответствует `^sfa\|sfi\|sfm\|sft\|karing\|singbox` | sing-box JSON |
| Нет суффикса, User-Agent соответствует `^clash` | Mihomo YAML |
| Нет суффикса, ни одно правило не подошло | Base64 (Remnawave `XRAY_BASE64`) |

Правила для случая без суффикса повторяют правила ответа Remnawave по умолчанию (SRR v1).

> **Пользовательские правила SRR.** Если ваша панель использует собственные правила SRR, настройте эквивалентные правила шлюза через [`CLIENT_FORMAT_RULES`](configure/environment.md#client-format-rules): они проверяются раньше встроенных правил выше, а суффикс пути по-прежнему имеет приоритет. Иначе заблокированное устройство может получить формат, который его приложение не разберёт. Настоящие ноды при этом не утекают, но клиент может сохранить свои старые ноды.

## Проверка заглушек (VERIFIED)

Эталонные фикстуры в `tests/fixtures/placeholders` были приняты реальными ядрами 2026-12-06.

| Ядро | Версия | Команда | Результат |
|---|---|---|---|
| Mihomo Meta | v1.19.34 | `mihomo -t` | `configuration file ... test is successful` |
| Xray | 26.11.9 | `xray run -test` | `Configuration OK.` |
| sing-box | 1.14.6 | `sing-box check` | Код выхода 0 |

Соглашения для заглушек:

- UUID синтетические: `00000000-0000-4000-8000-00000000000N`.
- Хост `blocked.invalid` (зарезервирован по RFC 2606).
- Профиль-заглушка Mihomo направляет трафик в `DIRECT` (`MATCH,DIRECT`). Приложение по-прежнему может обновляться и связаться с поддержкой.

## Заголовки для клиентов

| Заголовок | Happ | INCY | OneXray | Поведение шлюза |
|---|---|---|---|---|
| `announce` | DOCUMENTED: обычный текст или префикс `base64:`, не более 200 символов | DOCUMENTED: поддерживается base64, до 200 символов, 5 строк | Не описано | Всегда отправляет `base64:` + Base64(UTF-8). |
| `announce-url` | Не указан | DOCUMENTED | Не описано | Отправляется, когда задан `announce.url`. |
| `support-url` | DOCUMENTED | DOCUMENTED | Не описано | Отправляется только когда `supportUrl` не равен null (по умолчанию `null`). |
| `profile-update-interval` | DOCUMENTED (часы) | DOCUMENTED (часы) | Не описано | Отправляется только если настроен. |
| `sub-info-color`, `sub-info-text`, `sub-info-button-text`, `sub-info-button-link` | DOCUMENTED, но требует Happ Provider ID. Кодирование заголовков `sub-info-*` не описано. | Не указаны | Не описано | Текстовые значения используют префикс `base64:`: NOT VERIFIED. Отправляются только User-Agent Happ, когда включён `clients.happ.infoEnabled`. |
| `profile-description` | Не указан | DOCUMENTED (поддерживается base64) | Не описано | Отправляется только User-Agent INCY. |
| `profile-title` | Не указан | Не указан | Не описано | Шлюз его не изменяет. |
| `subscription-userinfo` | Не указан | Не указан | Не описано | При блокировке не отправляется. |
| `Cache-Control`, `Pragma`, `Expires` | Не указаны | Не указаны | Не описано | `no-store` во всех ответах. |
| `X-Device-Blocked` | Не указан | Не указан | Не описано | Необязательный `true` при блокировке. |
| `ETag`, `Last-Modified`, `304` | Не указаны | Не указаны | Не описано | При блокировке никогда не отправляются. |
| `If-None-Match`, `If-Modified-Since` | Не указаны | Не указаны | Не описано | Удаляются при проверяемых обновлениях, поэтому разблокировка возвращает настоящие ноды при следующем обновлении. |

## Матрица клиентов

Все столбцы с устройствами имеют статус NOT TESTED.

| Клиент | Как определяется | Формат | Отправка HWID | Проверка на устройстве |
|---|---|---|---|---|
| Happ | User-Agent содержит `happ` | Base64 (по умолчанию) | По документации Happ | NOT TESTED |
| INCY | User-Agent `INCY/<version>/<platform>` | Base64 | По документации INCY | NOT TESTED |
| OneXray | User-Agent `v2rayN/<ver> <full UA>` | Поддержка Base64 NOT VERIFIED (в его документации не заявлена). sing-box JSON не поддерживает. | Необязательно, по умолчанию выключено, отправляется как `x-hwid` | NOT TESTED |
| GUI на основе Mihomo (FlClash, Clash Verge и др.) | Правила Mihomo из таблицы форматов | Mihomo YAML | Зависит от GUI-приложения, а не от ядра | NOT TESTED |
| Stash | `^stash` или `/stash` | Mihomo YAML | По приложению Stash | NOT TESTED |
| Приложения sing-box (SFA, SFI, SFM, SFT, Karing) | `^sfa\|sfi\|sfm\|sft\|karing\|singbox` | sing-box JSON | По приложению | NOT TESTED |

## Источники

- https://docs.rw/learn-en/routing-rules/
- https://docs.rw/features/hwid-device-limit
- https://www.happ.su/main/ru/dev-docs/app-management
- https://docs.incy.cc/subscription-format/
- https://onexray.com/docs/servers/subscriptions/
- https://wiki.metacubex.one/en/config/proxies/vless/
- https://github.com/remnawave/subscription-page
- https://github.com/remnawave/backend
