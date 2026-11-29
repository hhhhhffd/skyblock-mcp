# skyblock-mcp

Приватный MCP-сервер Hypixel SkyBlock для Claude (веб, мобильное приложение, Claude Code).

Два процесса:

- `skyblock-mcp` (Rust): MCP по Streamable HTTP, все тулы, кэш, лимит запросов;
- `skyblock-networth` (Go, `networth/`): расчёт networth библиотекой
  [SkyHelper-Networth-Go](https://github.com/SkyCryptWebsite/SkyHelper-Networth-Go) (MIT), слушает только loopback.

## Тулы

| Тул | Что отдаёт |
|---|---|
| `overview`, `skills`, `slayers`, `dungeons` | сводка профиля и прогресс |
| `gear`, `inventory`, `accessories`, `pets` | предметы (нужен включённый Inventory API) |
| `collections`, `minions`, `misc` | коллекции, миньоны, эссенция, киллы, Crimson Isle, Rift, bestiary |
| `networth` | оценка по категориям |
| `forge`, `calendar` | готовность слотов кузни (с Quick Forge) и дата SkyBlock, мэр и события (время UTC) |
| `bazaar`, `auctions`, `item` | рынок и справочник предметов |
| `slang` | что значит словечко игроков (`edrag`, `aotv`, `hype`) |
| `wiki_search`, `wiki_page` | поиск и чтение community-вики (`rendered=true` раскрывает шаблоны) |
| `forum_search`, `forum_thread` | советы игроков из SkyBlock-разделов форума Hypixel |
| `watch` | наблюдения: цена bazaar, BIN-аукцион, готовность кузни, событие календаря, продажа своих лотов; события уходят на вебхук |
| `guide` | как пользоваться тулами и экономить контекст |

Профильные тулы принимают `player` (ник или UUID, по умолчанию `SKYBLOCK_IGN`), `profile` и `force`.
Каждый ответ ограничен примерно 4 КБ (обзор `gear` и `section=wardrobe` — 10 КБ); обрезанный список сообщает следующий `offset`.
Аргументы, которые вид не поддерживает, возвращают ошибку.
`auctions` умеет фильтровать по улучшениям и reforge (`with`), редкости (`rarity`) и звёздам (`min_stars`),
а также по качеству подземелий (`quality`) и этажу (`floor`); каждый лот заканчивается командой `/viewauction <uuid>`.
`bazaar` по точному названию или id показывает стакан: заявки на покупку и предложения о продаже с итогами;
`depth` задаёт число уровней, `min_sell` и `max_buy` считают, сколько предметов продаётся мгновенно по такой цене.
`gear` без аргументов показывает активного пета, надетую броню и снаряжение с суммой характеристик, оружие в хранилище и броню вне гардероба; каждая строка показывает звёзды, книги картофеля, рекомбинатор и качество подземелья и заканчивается `#ref`, если у предмета есть уникальный id.
`gear` с `query` ищет и надетое, и лежащее (включая личное хранилище и сохранённые наборы); если совпало не больше трёх предметов, показывает все чары, камни и улучшения. `#ref` (например `#baba24cd`) находит один предмет и показывает его полностью с местом и слотом. `quality` (минимум 0-50) и `floor` (F1-F7, M1-M7, E; F4 и M1 делят один тир) выводят подходящие предметы со всех мест.

## Наблюдения (`watch`)

`watch` создаёт условие, которое сервер проверяет раз в минуту (без запросов, пока наблюдений нет):

- `bazaar`: `item` и одно из `min_sell` (мгновенная продажа по этой цене или выше) или `max_buy`
  (мгновенная покупка по этой цене или ниже); `amount` — сколько предметов должно уйти по этой цене;
- `auction`: `item` и `max_price`, фильтры как у `auctions` (`with`, `rarity`, `min_stars`, `quality`, `floor`);
  имя понимается так же, как в `auctions`, опечатка ничего не находит;
- `forge`: `slots` = `any` (каждый готовый процесс) или `all` (когда готовы все), `player`, `profile`;
- `event`: название события календаря и `minutes_before` (по умолчанию 5);
- `my_auctions`: продажа лота игрока; лоты, уже проданные на момент создания, не сообщаются.

По умолчанию наблюдение срабатывает один раз; `repeat: true` оставляет его. Действует `expires_hours`
(по умолчанию 168, не больше 720), активных наблюдений не больше 20. `action: list` и `action: cancel` с `id`.

События отдаёт SSE на `GET /<EVENTS_SECRET_PATH>/webhook`. Без `EVENTS_SECRET_PATH` наблюдения не создаются.
Каждое событие — это `id: N` и `data: {"id","time","watch_id","kind","text"}`; раз в 25 секунд приходит
комментарий keep-alive. Хранятся последние 200 событий (в `DATA_DIR/events.json`), наблюдения — в `DATA_DIR/watches.json`.

```sh
curl -N http://127.0.0.1:8787/<EVENTS_SECRET_PATH>/webhook                    # все сохранённые и новые
curl -N -H 'Last-Event-ID: 12' http://127.0.0.1:8787/<EVENTS_SECRET_PATH>/webhook   # после события 12, затем новые
```

Сбой сети не меняет состояние наблюдения: оно не срабатывает и не сбрасывается, проверка повторится в следующую минуту.

## Сленг

Поисковые запросы переводятся в названия предметов в три слоя: твой файл `DATA_DIR/slang.txt`
(по умолчанию `data/slang.txt`), встроенный словарь `src/guide/slang.txt`, затем, если ничего не нашлось,
перенаправления вики. Если не помог ни один, тул предлагает похожие слова.

Научить новому слову — дописать строку в свой файл, перезапуск не нужен:

```
эдик, edik = Ender Dragon
dh : Dungeon Hub
```

`=` задаёт название предмета (подставляется в поиск), `:` — только объяснение.

Кэш: профиль, музей, garden и предметы по 15 с, Bazaar 20 с, аукционы 60 с, таблицы скиллов и коллекций 1 час,
константы и предметы NEU 6 часов, выборы мэра 5 минут, поиск форума 10 минут, треды 5 минут. `force=true` берёт свежие данные.

## Сборка

Нужны Rust 1.96+ и Go 1.26+ (сборка закреплена на `go1.26.4`, он скачается сам: зависимость `sonic`
не поддерживает 1.27).

```sh
scripts/build.sh        # dist/skyblock-mcp и dist/skyblock-networth
cargo test
(cd networth && GOTOOLCHAIN=go1.26.4 go test ./...)
```

## Локальный запуск

```sh
cp .env.example .env    # заполнить; секрет: openssl rand -hex 32
set -a; . ./.env; set +a
dist/skyblock-networth &
dist/skyblock-mcp
scripts/call.sh list
scripts/call.sh overview
scripts/call.sh bazaar '{"query":"enchanted diamond"}'
```

`skyblock-networth` читает только `NETWORTH_ADDR` (по умолчанию `127.0.0.1:8788`).

После поиска по аукционам `skyblock-mcp` держит около 160 МБ (пик около 190 МБ): он сам ограничивает
число арен glibc двумя, переменная `MALLOC_ARENA_MAX` это переопределяет.

## Подключение к Claude

1. Запустить оба бинаря на сервере и направить туннель на `http://127.0.0.1:8787`.
2. Добавить публичный hostname туннеля в `MCP_ALLOWED_HOSTS`, иначе запросы будут отклонены с 403.
3. В Claude: Settings → Connectors → Add custom connector, URL
   `https://<hostname>/<MCP_SECRET_PATH>/mcp`, без OAuth.

Секретные пути MCP и вебхука — единственная защита. Не публикуйте URL; для ротации поменяйте `MCP_SECRET_PATH`,
перезапустите сервер и обновите коннектор. Cloudflare видит путь запроса, поэтому не включайте
выгрузку логов запросов туда, куда не доверяете.

## Ограничения

- Networth и magical power — расчётные значения, они могут расходиться с игрой и SkyCrypt.
- Список недостающих аксессуаров приблизительный.
- Вики — `hypixelskyblock.minecraft.wiki`; официальная `wiki.hypixel.net` не отдаёт API серверам.
- Форум читается гостем со страниц сайта (API нет): при смене вёрстки тулы форума сломаются первыми.
- Ключ Hypixel: текст заявки в [HYPIXEL_APPLICATION.md](HYPIXEL_APPLICATION.md).

## Источники

Разбиение профиля на секции сделано по образцу [SkyCrypt](https://github.com/SkyCryptWebsite/SkyCrypt-Backend).
Данные: Hypixel API, Mojang API,
[NotEnoughUpdates-REPO](https://github.com/NotEnoughUpdates/NotEnoughUpdates-REPO),
[SkyHelperBot/Prices](https://github.com/SkyHelperBot/Prices),
[Hypixel SkyBlock Wiki](https://hypixelskyblock.minecraft.wiki) (CC BY-NC-SA),
[Hypixel Forums](https://hypixel.net/forums/).
Проект не связан с Hypixel и Mojang.
