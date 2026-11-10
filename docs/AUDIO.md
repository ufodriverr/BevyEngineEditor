# Audio

Sounds play from `AudioSource3d` components (see [COMPONENTS.md](COMPONENTS.md#audio)),
from scripts (`play_sound`, `play_clip_at_point`, `emit("play_audio", "Name")`) and
through **Audio Mixers**, like Unity's.

## Audio Mixer

An Audio Mixer is a `*.mixer.ron` file under `assets/` (Unity's AudioMixer asset):

* **Groups** in a tree: Master, and under it Music, SFX, UI, Voice ... (any
  depth). Each has a volume in dB (-80 .. +20; -80 is silent, 0 plays as
  recorded, -6 is about half), **M**ute (silent, with every group under it),
  **S**olo (while any group of the mixer is soloed, only soloed groups and the
  groups under them are heard) and **B**ypass (Unity's B bypasses a group's
  effects; this mixer has no effects, so B skips the group's own fader: its
  sound passes at 0 dB, for comparing with and without it).
* **Snapshots**: named sets of every group's volume (Unity's snapshots). The
  game starts at the start snapshot; `mixer_transition("Paused", 0.5)` blends
  to another over half a second (linearly in dB).
* **Exposed parameters**: a group's volume under a name scripts use (Unity's
  Exposed Parameters): `mixer_set("MusicVolume", -12.0)` holds that volume
  whatever the snapshot says until `mixer_clear("MusicVolume")`.

A sound plays through a group when its `AudioSource3d.output` names it:
`audio/main.mixer.ron#SFX` (the Inspector's Output field lists every mixer's
groups; empty = no mixer, the sound plays as it is). It then plays at its own
`volume` times its group's gain: the group's volume times every parent's up to
Master, 0 when one of them is muted or another group is soloed.

```text
Master  0 dB
  Music  -6 dB       a source at volume 0.8 on Music plays at 0.8 x 0.5 = 0.4
  SFX     0 dB
    Steps -80 dB     silent
  UI     (muted)     silent
```

### The window

Window ▸ Audio ▸ Audio Mixer (or double-click a `.mixer.ron` file, or the
Inspector's Open Audio Mixer):

* the toolbar picks the mixer and makes a new one (+ New Mixer, in
  `assets/audio/`; also Assets ▸ + ▸ Audio Mixer);
* **Snapshots**: click one and the faders edit it; while playing the game
  moves to it at once (right-click ▸ Transition Here in 1 s blends). `(start)`
  marks the start snapshot (right-click ▸ Set as Start Snapshot); + adds a copy
  of the selected one; double-click or right-click to rename, delete;
* **Groups**: the tree; + adds a group under the selected one; right-click:
  Add Child Group, Rename, Move Under, Expose Volume to Scripts, Delete;
* **Exposed Parameters**: rename, remove; while playing each shows its value,
  and Clear when a script set it;
* **strips**, one per group: the dB fader and a typed dB value for the
  selected snapshot, M / S / B, the exposed name, and while playing the volume
  the game uses now (`(script)` when a script set it). bevy_audio reports no
  sound levels, so there is no level meter.

A fader drag is one undo step when you let go. **Editing while playing is
heard at once** and kept in the file (Unity's Edit in Play Mode). Stop puts
every mixer back to its start snapshot and clears what scripts set.

### Scripts

| Function | What it does |
|----------|--------------|
| `mixer_set(name, db)` | Set an exposed parameter in dB (clamped to -80 .. 20). |
| `mixer_get(name)` | The parameter's value now (dB). |
| `mixer_clear(name)` | The parameter follows the snapshots again. |
| `mixer_transition(snapshot, seconds)` | Blend to a snapshot. |

They act on every loaded mixer that exposes the name (or has the snapshot);
an unknown name is an error that lists the ones there are. The project's
mixers load when the game starts. A volume slider in a menu:

```rhai
fn on_value_changed(v) {                       // a UI Slider, 0..1
    let db = if v <= 0.0001 { -80.0 } else { 20.0 * v.log() };
    mixer_set("MusicVolume", db);
}
```

### From Rust

The `Mixer` system parameter (`engine::prelude`) does what the script
functions do: `set(name, db)`, `clear(name)`, `transition_to(snapshot,
seconds)`, `get(name) -> Option<f32>`. The requests apply in `PostUpdate`
of the same frame. An unknown parameter or snapshot is an error naming the
ones there are, once per name, and the call returns `false` (as Unity's
`SetFloat`). `MIN_DB` / `MAX_DB`, `db_to_gain` / `gain_to_db` convert.

```rust
use engine::prelude::*;

#[system(Update)]
fn mixer_keys(keys: Res<ButtonInput<KeyCode>>, mut mixer: Mixer) {
    if keys.just_pressed(KeyCode::KeyM) {
        mixer.set("MusicVolume", MIN_DB);            // silent until cleared
    }
    if keys.just_pressed(KeyCode::KeyN) {
        mixer.clear("MusicVolume");                  // the snapshots again
    }
    if keys.just_pressed(KeyCode::KeyQ) {
        mixer.transition_to("Quiet", 1.0);
    }
}
```

Sounds from Rust: the `Sounds` parameter plays a file once by its path
(relative to `assets/`). `sounds.play(path)` is heard the same everywhere
(the Rhai `play_sound`, Unity's `PlayOneShot`); `sounds.play_at(path,
position)` plays it at a point in the world (Unity's `PlayClipAtPoint`).
`play_with_volume` / `play_at_with_volume` take a linear volume (1 = as
recorded). Each makes a temporary object that despawns when the sound ends
and when Play stops.

```rust
#[system(Update)]
fn chime(mut sounds: Sounds, keys: Res<ButtonInput<KeyCode>>) {
    if keys.just_pressed(KeyCode::KeyC) {
        sounds.play_with_volume("audio/coin.ogg", 0.8);
    }
}
```

With a `Handle<AudioSource>` at hand, the functions behind it take the
handle: `play_sound(&mut commands, handle, volume)` and
`play_clip_at_point(&mut commands, handle, position, volume)`.

### API

`editor.mixer_create {path, template: starter|empty}`, `editor.mixer_info
{path}` (no path: the project's mixers; while playing, `live` has the snapshot,
the blend, what scripts set, every group's dB and gain), `editor.mixer_edit
{path, ops}`: file ops (`add_group`, `remove_group`, `rename_group`,
`move_group`, `set_volume`, `set_group`, `add_snapshot`, `remove_snapshot`,
`rename_snapshot`, `set_start_snapshot`, `expose`, `unexpose`,
`rename_exposed`) as one undo step, and, while playing, live ops that act like
a script (`transition_to`, `set_param`, `clear_param`). See
[LLM_CONTROL.md](LLM_CONTROL.md).

### Not here

* Effects (low-pass, reverb, ducking, send / receive): bevy_audio 0.19 plays
  each sound on its own sink with a volume and a speed only, and has no place
  to put a filter on a group of sounds.
* Pitch per group and level meters (bevy_audio exposes no levels).
* `play_sound` / `play_clip_at_point` one-shots play without a mixer (Unity's
  PlayClipAtPoint has no output either); give them an `AudioSource3d` with an
  output instead.

The sample project's `audio/main.mixer.ron` drives the ambience of
`scenes/gameplay_demo.scn.ron` (its Music group): in Play, press M to mute
the music through `MusicVolume`, Q to blend to the `Quiet` snapshot and back.
