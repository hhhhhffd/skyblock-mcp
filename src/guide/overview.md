# Tools
Profile (take `player`, `profile`, `force`):
- overview: summary, profile list and whether a booster cookie is active. Start here.
- skills [section: mining|foraging|farming|fishing]
- gear [section: armor|equipment|weapons|wardrobe; or query, quality, floor; query #ref for one item]
- accessories [section: owned|missing|duplicates]
- pets
- buffs [section: consumables|perks|shards; sort for shards: level|rarity|name|id|remaining]: permanent buffs.
  `set` records consumables the API does not report.
- inventory [section: inventory|enderchest|backpacks|vault|sacks|potions|fishing|quiver|worn|wardrobe|accessories|other]
- collections [section: farming|mining|combat|foraging|fishing|rift]
- minions, slayers
- dungeons [section: floors|master]
- misc [section: essence|kills|crimson|rift|bestiary|museum]
- networth [section: category name]
- forge: each forge slot with its ready time (UTC) or READY
Calendar (no profile; `limit`): SkyBlock date, mayor, and upcoming events in UTC.
Market: bazaar [depth, min_sell, max_buy], auctions [with, rarity, min_stars, quality, floor], item (all need `query`).
Slang: slang(query) explains player words; market tools and list `query` understand them already.
List views accept `query`, `limit` (1 to 50, other values are an error) and `offset`; summaries
reject them.
Wiki (facts): wiki_search(query), wiki_page(title)
Forum (player advice): forum_search(query), forum_thread(thread)
Other topics: guide topic=profile | market | wiki | forum | context
