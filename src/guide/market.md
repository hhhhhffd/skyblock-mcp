# Market tools
- bazaar: "instabuy" is what you pay to buy now, "instasell" what you get selling now.
  Buy order + sell offer flipping earns about instabuy - instasell, minus tax (about 1.25%).
  Check weekly volume before suggesting a flip: high spread with tiny volume does not sell.
  An exact name or id, or a single match, also shows the order book: buy orders (instasell fills
  them) and sell offers (instabuy takes them), with totals. `depth` sets its levels; `min_sell` and
  `max_buy` count the items that trade at that price. The listed levels can be fewer than the total.
- auctions: only BIN auctions, matched by name or id (pets by pet type), cheapest first.
  To price an upgraded item pass `with` (e.g. "ether transmission, sharpness 7, recomb") and `min_stars`,
  so like is compared with like. `with` also matches reforges ("renowned") and pet items
  ("epic combat exp boost"); `rarity` (or "epic ender dragon" as the query) separates pet rarities.
  Each listing shows stars and its main upgrades. To price the owner's item, first read its upgrades
  with `gear` and a `query` naming it. `quality` (0-50) and `floor` (F7, M7, E) filter dungeon items;
  each listing ends with `/viewauction <uuid>` for the player to type in game.
  The index is refreshed at most once a minute; a refresh takes up to 20 seconds, so do not repeat the call.
- item: static reference data (id, rarity, NPC sell price).
- watch: asks for a message when a market or game condition comes true. `kind` bazaar (`min_sell` or
  `max_buy`, `amount` items), auction (`item`, `max_price`, with the same filters as auctions), forge
  (`slots` any or all, `minutes_before` to be told ahead of time), event (calendar event, `minutes_before`), my_auctions (a sale of the owner's
  auctions). A watch fires once unless `repeat` is true; at most 20 are active. `watch list` shows
  them, `watch cancel` with `id` removes one. Creating one needs the server to deliver events (WEBHOOK_SECRET_PATH, or WEBHOOK_MODE=discord).
