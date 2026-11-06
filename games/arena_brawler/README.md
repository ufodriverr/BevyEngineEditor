# Ashen Circle (arena_brawler)

An original class-based arena brawler made with BevyEngineEditor (Bevy 0.19) through its JSON-RPC API,
Rhai scripts, WGSL shaders and Blender-made props. Work was **paused** part-way (the owner changed
direction); this file says what exists. Editor gaps found on the way: [FEEDBACK.md](FEEDBACK.md).

## The game

Pick a hero, enter the Cinder Pit, survive five waves of ember creatures that pour in through four
glowing gates, ending with the Ember Tyrant.

- **Heroes** (one script, `scripts/player.rhai`, `class` param):
  - Warden (170 HP): Cleave (arc), Ram Charge (dash through foes), Bulwark (ward bubble, shove, -70% damage)
  - Hexblade (100 HP, deep mana): Ember Bolt (projectile), Frost Nova (AoE + slow), Blink (teleport, stops at walls)
  - Thornseer (120 HP): Thorn Shot (fast projectile), Bramble Volley (fan of 5), Mending Bloom (heal)
- **Enemies** (`scripts/enemy.rhai`, `kind` param): Ashling (chaser), Cinder Spitter (keeps distance, spits),
  Slag Brute (mini-boss, telegraphed slam), Ember Tyrant (boss: slams + spit triplets, phase 2 summons, phase 3 spiral rings).
- **Loot**: health / mana orbs and six gear items (Ember Signet, Glass Focus, Cinderplate, Ashwalker Boots,
  Thirsting Thorn, Runed Edge) that change power, cooldowns, max HP, speed, lifesteal. Auto-equip into an empty slot,
  otherwise into the bag.
- **HUD**: HP / MP bars, ability cooldowns, gear, bag, wave counter, boss bar, banner, game over / victory.

## Controls

WASD move, Space / J / left mouse basic attack, Q / K ability 1, E / L ability 2, I bag, 1-4 equip from bag,
R restart after game over, M or Esc back to the menu scene.

## What exists

| Kind | Files |
|---|---|
| Scenes | `scenes/arena_warden.scn.ron` (Arena prefab + Warden hero; playable), `scenes/arena_dev.scn.ron` (the arena before it became a prefab) |
| Prefabs | `Arena`, `Hero_Warden`, `Hero_Hexblade`, `Hero_Thornseer`, `Enemy_Ashling`, `Enemy_Spitter`, `Enemy_Brute`, `Enemy_Tyrant`, `Shot_Ember`, `Shot_Thorn`, `Shot_Spit`, `Shot_Cinder`, `Loot_Health`, `Loot_Mana`, `Loot_Gear` (all built through the API by `_dev/build_prefabs.py` / `_dev/build_arena.py`) |
| Scripts | `player.rhai`, `enemy.rhai`, `director.rhai` (waves, HUD, shake, game over), `shot.rhai`, `loot.rhai`, `menu.rhai` (written, scene not built yet) |
| Shaders | `rune_floor.wgsl` (flagstones + animated summoning circle, surge / red phase params), `enemy.wgsl` (rim, glowing veins, hit flash, dissolve on death, enrage), `pickup.wgsl` (vertex bob + breathe, fresnel, shine), `ward_bubble.wgsl` (transparent hex shield) |
| Models | `models/column.glb`, `brazier.glb`, `obelisk.glb` (Blender script `_blender/props.py`, preview `_blender/props_preview.png`) |
| Materials | `ash_wall`, `charred_wood`, `ember_glow` (`.material.ron`, written by hand: no API to create one) |
| Audio | sounds copied from capture-kit-bevy `assets/sfx` (MIT) |

Runtime spawning (projectiles, waves, loot) goes through Spawner components that scripts drive with
`this.set("Spawner", #{ count: n + 1, ... })`, because the script `spawn()` function cannot be called
(see FEEDBACK.md).

Not done yet: the menu scene (`scenes/menu.scn.ron`), `arena_hexblade` / `arena_thornseer` scenes (same as
arena_warden with the Hero instance's Prefab path changed), fixing `\n` in two backtick strings of
`director.rhai`, HUD layout tuning, balance, `editor.build`. `scripts/_test/` and `prefabs/Dummy.scn.ron` are
throwaway experiments.

## Play it in the editor

1. Start the editor on this project: `bevy-editor --project games/arena_brawler`.
2. Open `scenes/arena_warden.scn.ron`, switch to the Game view and press Play.
3. Save before Play: Stop currently can crash the editor after spawners spawned prefabs (FEEDBACK.md, first blocker).

The build (`editor.build`) has not been tried yet.
