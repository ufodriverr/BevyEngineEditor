# Data assets, missing components and runtime-only state

Three things about a game's own Rust types and the files that hold them, each
the Unity feature of the same job.

## Data assets (Unity's ScriptableObject)

A data asset is a value of a game's own reflected type saved as a file in
`assets/` (`*.asset.ron`). Components point at the file instead of holding a
copy, so a weapon table or a movement tempo is written once and shared by
every level.

### In the game's code

```rust
use editor_runtime::{DataAssetAppExt, DataRef};
use editor_runtime::data_asset::{DataAsset, DataAssetChanged, DataAssetHandles};

/// The type: `Reflect` with `#[reflect(Default)]`.
#[derive(Reflect, Clone, Default)]
#[reflect(Default)]
pub struct WeaponTable {
    pub weapons: Vec<Weapon>,
}

/// A component that points at a file of it.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct Armory {
    pub table: DataRef<WeaponTable>,
}

app.register_data_asset::<WeaponTable>();
```

`register_data_asset` registers the type, its `DataRef<T>` and the Create menu
item. Reading the value:

```rust
fn system(q: Query<&Armory>, mut handles: ResMut<DataAssetHandles>, server: Res<AssetServer>, assets: Res<Assets<DataAsset>>) {
    for armory in &q {
        handles.load(&server, &armory.table.path); // once per file: keeps it loaded
        if let Some(table) = armory.table.get(&handles, &assets) {
            // table: &WeaponTable
        }
    }
}
```

The file loads asynchronously (a few frames after the scene). The
`DataAssetChanged { path }` event (an observer event, triggered while editing
too) says when a file loaded or changed: an edit in the Inspector, the file
saved on disk (hot reload), `editor.data_asset`. `DataRef::is(&ev.path)` tells
whether it is the file a component points at. Arena Test copies its tuning into
`ArenaRules` this way (`games/arena_test/crates/arena_test/src/rules.rs`:
`on_rules_inserted`, `on_tuning_changed`).

### In the editor

- **Create**: Assets ▸ ➕ (or right-click a folder ▸ Create) ▸ 📄 Data Asset ▸
  the type. The file holds the type's default.
- **Edit**: click the file; the Inspector shows its fields. A change is written
  to the file at once and reaches every component pointing at it, also while
  playing. (Like physics material files, edits are not undo steps.)
- **Point at it**: a `DataRef<T>` field is an object field ("📄 arena_tuning
  (ArenaTuning)", "None (ArenaTuning)"): drop the file on it from the Assets
  panel, or ☉ to pick one. Only files holding a `T` are accepted and listed.
- Double-click a data asset to open its text in the Code tab.

### Through the API

| Call | Does |
|---|---|
| `editor.data_asset {}` | the registered types: `{types: [{name, type_path, default}]}` |
| `editor.create_asset {type, path, value?}` | a new file of the type (its default, `value` merged in) |
| `editor.data_asset {path}` | `{path, type, value, notes}` |
| `editor.data_asset {path, value}` | merge `value` into the file (as `editor.set_component` merges) and save it |
| `editor.set_component {entity, component, value: {"table": {"path": "data/weapons.asset.ron"}}}` | point a component at a file |

Values are Bevy reflect JSON, the format `editor.entity` shows.

### The file

Bevy's reflect format, one entry naming the type:

```ron
{
  "arena_test::rules::ArenaTuning": (
    movement: (
      hp_max: 100.0,
      ...
    ),
    weapons: [ ... ],
  ),
}
```

Reading is forgiving like scenes (below): a field the file lacks takes its
default, a field the type no longer has is dropped with a warning in the
Console.

## Scene files a program doesn't fully know (Unity's "Missing (Mono Script)")

A scene of a game with Rust code holds that game's components. Opened in
an editor that has not loaded the game's code (while it still compiles, when
it does not compile, or in an editor built without hot reload), each such
component is kept as its RON text in
`editor_runtime::scene_format::MissingComponents`:

- the Inspector shows a warning card per component ("⚠ ArenaRules
  (Missing)": "Missing component: arena_test::rules::ArenaRules - the game
  that defines it isn't loaded"), with its saved text and ✖ to remove it;
- `editor.entity` lists them in `missing: [{type, short, reason, note, ron}]`;
- opening the scene says how many were kept (status bar, Console);
- saving writes each one back exactly as it was, so opening and saving such a
  scene loses nothing. Play / Stop and undo keep them too (their snapshots are
  the same text), and prefab files are read the same way.

The same goes for a component whose type is known but whose value can't be
read (the reason then says why): it is kept, not lost, and the rest of the
scene loads.

**Fields.** A component missing a field takes the field's default (the type's
`Default`, or the field type's own; `None` for an `Option`). A field the type
no longer has is dropped with a warning. Scenes that load under Bevy's own
rules load exactly as before: every component is first read the strict way.

## Runtime-only components (Unity's debug Inspector)

State a game adds to objects while playing (hit points, the current move) can
be reflected so the Inspector and `editor.entity` show it, without becoming
part of the scene. Mark the type with the `LiveState` type data:

```rust
use editor_runtime::ReflectLiveState;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default, LiveState)]
pub struct FighterStatus { pub hp: f32, pub state: String }
```

A `LiveState` component is shown read-only in the Inspector's main list, is
never offered in Add Component, is never saved into a scene (a game's other
reflected components become scene components; these don't), and Stop takes it
off with the rest of the play state. Arena Test's `FighterStatus` is one.
