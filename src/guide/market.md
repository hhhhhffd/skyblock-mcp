# Market tools
- bazaar: "instabuy" is what you pay to buy now, "instasell" what you get selling now.
  Buy order + sell offer flipping earns about instabuy - instasell, minus tax (about 1.25%).
  Check weekly volume before suggesting a flip: high spread with tiny volume does not sell.
- auctions: only BIN auctions, matched by name or id (pets by pet type), cheapest first.
  To price an upgraded item pass `with` (e.g. "ether transmission, sharpness 7, recomb") and `min_stars`,
  so like is compared with like. `with` also matches reforges ("renowned") and pet items
  ("epic combat exp boost"); `rarity` (or "epic ender dragon" as the query) separates pet rarities.
  Each listing shows stars and its main upgrades. To price the owner's item, first read its upgrades
  with `gear` and a `query` naming it.
  The index is refreshed at most once a minute; a refresh takes up to 20 seconds, so do not repeat the call.
- item: static reference data (id, rarity, NPC sell price).
