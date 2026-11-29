# Заявка на ключ Hypixel API

Подаётся вручную на <https://developer.hypixel.net/> под твоим аккаунтом (Create App / API key request).
Названия полей формы могут отличаться, тексты ниже перенеси по смыслу. Перед отправкой проверь, что всё
соответствует действительности, и прочитай актуальную API Policy на том же сайте.

## Name

skyblock-mcp

## Description

skyblock-mcp is a private, read-only assistant tool for Hypixel SkyBlock. It is a Model Context Protocol
(MCP) server that lets my own AI assistant (Claude) answer my questions about my SkyBlock progress and the
economy: profile summary, skills, gear, accessories, pets, inventory, collections, minions, slayers,
dungeons, estimated networth, Bazaar prices and active BIN auctions. On my request it can also look up
another player's public SkyBlock data by name, the same way public profile viewers do.

I am the only user. The server is reachable only through a secret URL that I do not share. It is not a
public website or bot, it is not monetized, it does not automate anything in game and it does not
interact with the game client.

## Endpoints used

- /v2/skyblock/profiles, /v2/skyblock/museum, /v2/skyblock/garden (API key)
- /v2/skyblock/bazaar, /v2/skyblock/auctions
- /v2/resources/skyblock/items, /skills, /collections

## Expected usage and caching

Low volume, on demand only: no background polling and no crawling of players. Requests happen only when I
ask a question, typically a few dozen per hour at most.

- Profile, museum, garden and item data: cached in memory for 15 seconds.
- Bazaar: cached for 20 seconds. Auctions: cached for 60 seconds.
- Skill and collection tables: cached for 1 hour.
- The server enforces its own limit below the key quota (290 requests per 5 minutes) and backs off on HTTP 429.

## Data handling

Player data is held only in memory for the cache lifetime. Nothing is stored in a database, sold, or
redistributed. Answers are processed by the AI assistant I use (Anthropic Claude) to reply to me.
