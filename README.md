<div align="center">

<h1>skyblock-mcp</h1>

<hr>

<p><b>Three things in one place: your Hypixel SkyBlock profile, the live market and game knowledge, served to Claude over MCP.</b></p>

<p>
<img alt="Rust edition 2024" src="https://img.shields.io/badge/RUST-edition_2024-000000?style=flat-square&logo=rust&logoColor=white">
<img alt="Go 1.26.4" src="https://img.shields.io/badge/GO-1.26.4-00ADD8?style=flat-square&logo=go&logoColor=white">
<img alt="axum 0.8" src="https://img.shields.io/badge/AXUM-0.8-5A45FF?style=flat-square">
<img alt="MCP via rmcp 3.12" src="https://img.shields.io/badge/MCP-rmcp_3.12-D97757?style=flat-square&logo=modelcontextprotocol&logoColor=white">
</p>

<p>
<img alt="MIT license" src="https://img.shields.io/badge/LICENSE-MIT-2EA44F?style=flat-square">
</p>

<p>
<a href="#architecture-deep-dive">Architecture</a> ·
<a href="#setup--deployment">Build</a>
</p>

</div>

## Executive Summary

`skyblock-mcp` is a self-hosted MCP server that lets Claude (web, mobile, Claude Code) answer questions about a Hypixel SkyBlock account, the in-game economy and game mechanics.

The raw Hypixel API returns large, nested payloads that are expensive to put into a model context. The server decodes, joins and filters them into 26 narrow tools with size-capped answers, plus server-side watches and goals. It only reads game data and never touches the game client.

## Technical Stack

| Group | Technology | Role |
|---|---|---|
| Core | Rust (edition 2024), tokio, axum 0.8 | MCP server, HTTP routing, background tasks |
| Core | rmcp 3.12 | MCP over Streamable HTTP, stateless mode |
| Core | Go 1.26.4, [SkyHelper-Networth-Go](https://github.com/SkyCryptWebsite/SkyHelper-Networth-Go) (MIT) | Networth calculation in a separate process |
| Data | In-memory TTL cache | API responses, one shared fetch per key |
| Data | JSON files in `DATA_DIR` | Goals, watches, consumed items, user slang, NEU constants |
| Data | `reqwest`, `scraper`, `fastnbt`, `flate2` | API clients, forum HTML parsing, item NBT decoding |
| Infra | Any HTTPS tunnel (for example `cloudflared`) | Public hostname for the loopback listener |

There is no database and no container setup: the two binaries run directly on the host.

## Architecture Deep Dive

### System diagram

```mermaid
flowchart LR
    user["User"] --> claude["Claude"]
    claude -->|"MCP over HTTPS"| tunnel["Tunnel"]
    tunnel --> server

    subgraph host["Host, loopback only"]
        server["skyblock-mcp (Rust)<br/>127.0.0.1:8787"]
        networth["skyblock-networth (Go)<br/>127.0.0.1:8788"]
        cache[("TTL cache")]
        files[("DATA_DIR<br/>JSON files")]
        server -->|"POST /networth"| networth
        server <--> cache
        server <--> files
    end

    server --> hypixel["Hypixel API / Mojang API"]
    server --> neu["NotEnoughUpdates-REPO"]
    server --> web["Community wiki / Hypixel Forums"]
    networth --> prices["Item prices and item list"]
    server -.->|"watch events"| events["SSE client or Discord webhook"]
```

### Watch flow

```mermaid
sequenceDiagram
    participant C as Claude
    participant S as skyblock-mcp
    participant H as Hypixel API
    participant D as SSE client or Discord

    C->>S: watch (action: create)
    S->>S: save to watch_state.json
    loop every 50 s while watches exist
        S->>H: bazaar, auctions or profile data
        H-->>S: current state
        opt condition met
            S->>S: store the event
            S->>D: deliver the event
        end
    end
```

### Decisions

- **Networth in a separate Go process.** The calculation comes from an existing Go library, so the server calls it over loopback instead of reimplementing it. If it is down, only the networth data is unavailable.
- **Stateless MCP transport.** Legacy session mode is off and responses are plain JSON, so restarting the server does not break connected clients.
- **Secret URL instead of OAuth.** A single-user server needs no accounts. The MCP path holds a secret of at least 32 characters, and every other path is redirected to the player's public stats page.
- **Files instead of a database.** The persistent state is small (goals, watches, consumed items), and JSON files in `DATA_DIR` need nothing to administer.

### Caching and limits

| Data | Cache lifetime |
|---|---|
| Profile, museum, garden, item list | 15 s |
| Bazaar | 20 s |
| Auctions | 60 s |
| Mayor election | 5 min |
| Forum search / forum threads | 10 min / 5 min |
| Skill and collection tables | 1 h |
| NEU constants and items | 6 h |

- `force=true` fetches fresh data.
- Requests that use the API key are capped at 290 per 5 minutes, slightly under the key quota of 300.
- After an auction search `skyblock-mcp` holds about 160 MB (peak about 190 MB). It limits glibc to two memory arenas; `MALLOC_ARENA_MAX` overrides this.

## Project Structure

```text
.
├── src/              # MCP server (Rust)
│   ├── tools/        # one module per tool
│   └── guide/        # server instructions, tool guide topics, built-in slang
├── networth/         # networth service (Go)
├── scripts/          # build.sh (release build), call.sh (local tool calls)
├── .env.example      # configuration template
└── Cargo.toml        # server manifest
```

## Setup & Deployment

### Requirements

- Linux or another Unix (the server uses Unix signals).
- Rust 1.96+ and Go 1.26+. The Go build is pinned to `go1.26.4`, which downloads itself: the `sonic` dependency does not support Go 1.27.
- A Hypixel API key from <https://developer.hypixel.net/>.
- `curl` and `jq` for `scripts/call.sh`.

### Build and test

```sh
scripts/build.sh        # dist/skyblock-mcp and dist/skyblock-networth
cargo test
(cd networth && GOTOOLCHAIN=go1.26.4 go test ./...)
```

### Run locally

```sh
cp .env.example .env    # fill it in; secrets: openssl rand -hex 32
set -a; . ./.env; set +a
dist/skyblock-networth &
dist/skyblock-mcp
```

Then, from another shell:

```sh
scripts/call.sh list
scripts/call.sh overview
scripts/call.sh bazaar '{"query":"enchanted diamond"}'
```

### Configuration

| Variable | Default | Purpose |
|---|---|---|
| `HYPIXEL_API_KEY` | required | Hypixel API key |
| `SKYBLOCK_IGN` | required | Minecraft name used when a tool call names no player |
| `SKYBLOCK_PROFILE` | empty | Default profile cute name; empty means the one selected in game |
| `MCP_SECRET_PATH` | required | Secret URL segment, the only authentication |
| `WEBHOOK_MODE` | `secret` | Where watch events go: `secret` (SSE) or `discord` |
| `WEBHOOK_SECRET_PATH` | empty | Secret URL segment of the SSE route; must differ from `MCP_SECRET_PATH` |
| `WEBHOOK_DISCORD_URL` | empty | Discord webhook URL (https), used in `discord` mode only |
| `BIND_ADDR` | `127.0.0.1:8787` | Listen address |
| `MCP_ALLOWED_HOSTS` | empty | Public hostnames of the tunnel, comma separated; loopback is always allowed |
| `NETWORTH_URL` | `http://127.0.0.1:8788` | Address of the networth service |
| `DATA_DIR` | `data` | Directory for state files and NEU constants |

`skyblock-networth` reads only `NETWORTH_ADDR` (default `127.0.0.1:8788`). It has no authentication, so keep it on loopback.

### Connect to Claude

1. Run both binaries on the server and point the tunnel at `http://127.0.0.1:8787`.
2. Add the tunnel's public hostname to `MCP_ALLOWED_HOSTS`, otherwise requests are rejected with 403.
3. In Claude open Settings → Connectors → Add custom connector and enter `https://<hostname>/<MCP_SECRET_PATH>/mcp`, without OAuth.

> [!WARNING]
> The secret paths of MCP and the webhook are the only protection. Do not publish the URLs. To rotate, change `MCP_SECRET_PATH`, restart the server and update the connector.
> Cloudflare sees the request path, so do not export request logs to a place you do not trust.

## Tools

| Tool | Returns |
|---|---|
| `overview`, `skills`, `slayers`, `dungeons` | Profile summary and progression |
| `gear`, `inventory`, `accessories`, `pets` | Items (the in-game Inventory API setting must be on) |
| `collections`, `minions`, `misc` | Collections, minions; essence, kills, Crimson Isle, Rift, bestiary, museum donations and milestone |
| `buffs` | Permanent buffs: consumed items, perks, syphoned shards; what the API lacks is recorded by hand |
| `networth` | Estimate by category |
| `forge`, `calendar` | Forge slot readiness (with Quick Forge); SkyBlock date, mayor and events (UTC) |
| `bazaar`, `auctions`, `item` | Market and item reference |
| `slang` | What a player word means (`edrag`, `aotv`, `hype`) |
| `wiki_search`, `wiki_page` | Community wiki search and reading (`rendered=true` expands templates) |
| `forum_search`, `forum_thread` | Player advice from the SkyBlock sections of the Hypixel forums |
| `watch` | Conditions the server checks and reports as events |
| `goal` | Player goals: notes and tracked targets |
| `guide` | How to use the tools while keeping the context small |

Profile tools accept `player` (name or UUID, `SKYBLOCK_IGN` by default), `profile` and `force`. An answer is capped at about 4 KB (10 KB for the `gear` overview and `section=wardrobe`); a truncated list reports the next `offset`. Arguments a view does not support, and `limit` outside 1–50, return an error.

<details>
<summary>Item search and market details</summary>

- `overview` shows whether a Booster Cookie is active (the API has no expiry time).
- Stars are written the same way everywhere: `Hyperion ★8`. Gemstones are shown by slot: `gemstones: [Fine Jasper] [empty]` in `gear` and `gems: …` in `auctions` (the `with` filter understands `gem ruby`).
- `auctions` filters by upgrades and reforge (`with`), `rarity`, stars (`min_stars`), dungeon `quality` and `floor`; each listing ends with a `/viewauction <uuid>` command.
- `bazaar` with an exact name or id shows the order book with totals. `depth` sets the number of levels; `min_sell` and `max_buy` count how many items trade instantly at that price.
- `gear` without arguments shows the active pet, worn armor and equipment with stat totals, weapons in storage and armor outside the wardrobe. Each row shows stars, potato books, recombobulator and dungeon quality, and ends with `#ref` if the item has a unique id.
- `gear` with `query` searches worn and stored items, including personal storage and saved sets. With three matches or fewer it shows all enchantments, gemstones and upgrades.
- A `#ref` (for example `#baba24cd`) finds one item and shows it in full with place and slot.
- `quality` (minimum 0–50) and `floor` (F1–F7, M1–M7, E; F4 and M1 share a tier) list suitable items from all places.

</details>

<details>
<summary>Goals (<code>goal</code>)</summary>

Goals are stored in `DATA_DIR/goals.json`. Actions: `add`, `list`, `edit` (by `id`), `remove` (by `id`).

- Without `track` a goal is a note marked done by hand: `edit` with `done: true` or `false`.
- `track: purse`, `bank`, `networth` or `magical_power` with a `target` number (for example `5000000000`).
- `track: item` with `item`: an item or pet the profile owns, in any storage, worn or as a pet. Names are understood as in `item`, including slang.

Tracked goals are checked on `list` and on change. A reached goal is marked `[x]` for good, even if the value drops later. The server owner's profile is checked. If data is missing (for example networth without `skyblock-networth`), the goal says why its progress is unknown and the others are still shown.

</details>

<details>
<summary>Permanent buffs (<code>buffs</code>)</summary>

Without `section` it returns a summary. Sections:

- `consumables`: 25 items that buff forever (Reaper Pepper, Festering Maggot, Dwarven O's and so on) with count, maximum and effect of one. `[API]` comes from the profile, `[by hand]` was recorded manually, `[unknown]` is unknown.
- `perks`: essence shop perks, Jacob's perks and community upgrades.
- `shards`: attributes from syphoned shards; `sort`: `level` (default), `rarity`, `name`, `id` (attribute menu order), `remaining` (closest to the maximum).

The API reports only Metaphysical Serum, Reaper Pepper, McGrubber's Burger, Wriggling Larva, Refined Bottle of Jyrre, Refined Dark Cacao Truffle, Teleporter Pill and both toolkits. The rest is recorded with `set`, for example `{"set": {"festering maggot": 5, "bee saliva": 2}}`. The number is the total consumed, not an increment. Records are kept in `DATA_DIR/consumed.json` per player and profile.

</details>

<details>
<summary>Watches (<code>watch</code>)</summary>

The server checks conditions every 50 seconds and sends no requests while there are no watches.

| Kind | Arguments | Fires when |
|---|---|---|
| `bazaar` | `item`, `min_sell` or `max_buy`, `amount` | Instant sell reaches `min_sell`, or instant buy reaches `max_buy`, for `amount` items |
| `auction` | `item`, `max_price`, filters as in `auctions` | A BIN at or below the price appears |
| `forge` | `slots` (`any` or `all`), `minutes_before`, `player`, `profile` | A process, or all of them, is ready |
| `event` | event name, `minutes_before` | The nearest occurrence is that close |
| `my_auctions` | player | One of the player's listings sells |

- `auction`: the name is resolved to one item at creation (`hyperion` is HYPERION, not "Hyperion Skin"). A typo finds nothing, and `with` must match some listing of that item.
- `forge`: `minutes_before` defaults to 0 (when ready). With `all` it counts from the last process. Each process is reported once.
- `event`: `minutes_before` defaults to 5 and must be under 60 for hourly events. One occurrence is reported per check.
- `my_auctions`: listings already sold at creation are not reported. A listing that disappears waits up to 5 minutes for the `auctions_ended` feed, which covers about 60 seconds and lags a few seconds. In rare cases, such as the feed lagging more than the overlap between checks, a sale is not reported.

A watch fires once by default; `repeat: true` keeps it. It lives for `expires_hours` (default 168, at most 720), and at most 20 watches can be active. Use `action: list` and `action: cancel` with `id`.

A network failure does not change a watch: it neither fires nor resets, and the check repeats in the next cycle. The last 200 events are kept, together with the watches, in `DATA_DIR/watch_state.json`.

#### Event delivery

`secret` mode (default) serves SSE on `GET /<WEBHOOK_SECRET_PATH>/webhook`. Without `WEBHOOK_SECRET_PATH` watches cannot be created. Each event is `id: N` and `data: {"id","time","watch_id","kind","text"}`, with a keep-alive comment every 25 seconds.

```sh
curl -N http://127.0.0.1:8787/<WEBHOOK_SECRET_PATH>/webhook                          # stored and new events
curl -N -H 'Last-Event-ID: 12' http://127.0.0.1:8787/<WEBHOOK_SECRET_PATH>/webhook   # after event 12, then new
```

`discord` mode POSTs each new event to `WEBHOOK_DISCORD_URL` as one message `[kind] text`, in order, and neither uses `WEBHOOK_SECRET_PATH` nor exposes the SSE route.

- Mentions are disabled, so item and player names ping nobody.
- Network errors, 5xx and 429 (honoring `retry_after`) are retried without delaying checks; other 4xx drop the message with a log entry.
- Switching the mode on sends only new events. The position is saved and survives restarts.
- The webhook URL is a secret and never appears in logs or errors.

</details>

<details>
<summary>Player slang</summary>

Search queries are translated into item names in three layers: your file `DATA_DIR/slang.txt`, the built-in `src/guide/slang.txt`, then wiki redirects if nothing was found. If none helps, the tool suggests similar words.

To teach a new word, add a line to your file; no restart is needed:

```text
эдик, edik = Ender Dragon
dh : Dungeon Hub
```

`=` sets the item name used in the search, `:` is only an explanation.

</details>

## Limitations

- Networth and magical power are calculated values and may differ from the game and SkyCrypt.
- The list of missing accessories is approximate.
- The wiki source is `hypixelskyblock.minecraft.wiki`; the official `wiki.hypixel.net` does not serve its API to servers.
- The forum has no API and is read as a guest from the site's pages, so forum tools break first if the layout changes.

## Credits

The profile section layout follows [SkyCrypt](https://github.com/SkyCryptWebsite/SkyCrypt-Backend).
Data: Hypixel API, Mojang API, [NotEnoughUpdates-REPO](https://github.com/NotEnoughUpdates/NotEnoughUpdates-REPO), [SkyHelperBot/Prices](https://github.com/SkyHelperBot/Prices), [Hypixel SkyBlock Wiki](https://hypixelskyblock.minecraft.wiki) (CC BY-NC-SA), [Hypixel Forums](https://hypixel.net/forums/).
This project is not affiliated with Hypixel or Mojang.

## License

[MIT](LICENSE)
