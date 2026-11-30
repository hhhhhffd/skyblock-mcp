# Profile tools
- `player` omitted = server owner. Any Minecraft name or UUID works.
- `profile` is the cute name (see `overview`). Omitted = owner's configured profile, else the one selected in game.
- Data is cached for 15 seconds. `force=true` fetches again.
- "inventory API disabled" or empty containers: the player must enable it in SkyBlock Menu > Settings > API Settings.
- Hypixel data lags behind the game: it updates when the player switches servers or on autosave.
- To find an item anywhere: `inventory` with only `query`. For its upgrades: `gear` with only `query`; `inventory` shows `#ref` for a single item, and `gear` with that `#ref` shows it in full, with its slot.
- Backpacks are numbered as in game (from 1); `inventory` section "backpack 3" shows one.
- Buffs are in `overview`. The API has no God Potion flag and no cookie expiry: God Potion is
  inferred from its effects, and times are as of the last game save. A God Potion or mixin active
  in game may be missing from the API: "not visible" does not mean the player has none.
- Powder shows the raw API fields: available and spent.
- Networth is an estimate from third-party price data.
