# Profile tools
- `player` omitted = server owner. Any Minecraft name or UUID works.
- `profile` is the cute name (see `overview`). Omitted = owner's configured profile, else the one selected in game.
- Data is cached for 15 seconds. `force=true` fetches again.
- "inventory API disabled" or empty containers: the player must enable it in SkyBlock Menu > Settings > API Settings.
- Hypixel data lags behind the game: it updates when the player switches servers or on autosave.
- To find an item anywhere: `inventory` with only `query`. For its upgrades: `gear` with only `query`; `inventory` shows `#ref` for a single item, and `gear` with that `#ref` shows it in full, with its slot.
- Backpacks are numbered as in game (from 1); `inventory` section "backpack 3" shows one.
- `overview` tells whether a booster cookie is active; the API does not say when it ends.
- `buffs` marks each consumable [API], [by hand] or [unknown]. A screenshot of the in-game Consumables tasks
  shows which are finished (full XP = maximum eaten); save those with `set`.
- Powder and whispers: `powder_mithril` (and the like) is what the player has now, `…_total` adds what is spent and would come back on a reset.
- Networth is an estimate from third-party price data.
