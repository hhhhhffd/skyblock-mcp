# Market tools
- bazaar: "instabuy" is what you pay to buy now, "instasell" what you get selling now.
  Buy order + sell offer flipping earns about instabuy - instasell, minus tax (about 1.25%).
  Check weekly volume before suggesting a flip: high spread with tiny volume does not sell.
- auctions: only BIN auctions, matched by name or id (pets by pet type), cheapest first.
  To price an upgraded item pass `with` (e.g. "ether transmission, sharpness 7, recomb") and `min_stars`,
  so like is compared with like. Each listing shows stars and its main upgrades.
  The index is refreshed at most once a minute; the first call takes a few seconds.
- item: static reference data (id, rarity, NPC sell price).
