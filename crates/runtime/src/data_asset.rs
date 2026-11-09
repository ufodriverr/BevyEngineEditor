//! Data assets: a game's own reflected Rust type saved as an asset file
//! (`*.asset.ron`), Unity's ScriptableObject. A weapon table or a movement
//! tempo lives in one file that every scene's components point at.
//!
//! - A game registers the type: `app.register_data_asset::<WeaponTable>()`
//!   (the type derives `Reflect` with `#[reflect(Default)]`).
//! - The editor creates files of it (Assets > Create > Data Asset >
//!   WeaponTable, or `editor.create_asset`), edits them in the Inspector when
//!   the file is selected, and `editor.data_asset` reads / changes them.
//! - A component points at a file with a [`DataRef<T>`] field: the Inspector
//!   shows it as an object field that only takes files of type `T`.
//! - The game reads the value with [`DataRef::get`] (through
//!   [`DataAssetHandles`] and `Assets<DataAsset>`), and hears about a file that
//!   loaded or changed (hot reload, an Inspector edit) through the
//!   [`DataAssetChanged`] event.
//!
//! The file is Bevy's reflect format, one entry naming the type:
//! `{ "my_game::WeaponTable": ( weapons: [ ... ] ) }`. Reading it is
//! forgiving like scenes (`scene_format`): a missing field takes its default,
//! an unknown one is dropped with a warning.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::marker::PhantomData;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, EphemeralHandleBehavior, HandleSerializeProcessor, LoadContext, LoadFromPath};
use bevy::prelude::*;
use bevy::reflect::serde::ReflectSerializer;
use bevy::reflect::{FromType, GetTypeRegistration, TypeRegistry, TypeRegistryArc};

use crate::scene_format;

/// File extension of data assets (without the leading dot).
pub const DATA_ASSET_EXTENSION: &str = "asset.ron";

pub fn is_data_asset_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".asset.ron")
}

/// A data asset file, loaded: its type and its value (a real `T`).
#[derive(Asset, TypePath, Debug)]
pub struct DataAsset {
    /// The full type path the file names.
    pub type_path: String,
    pub value: Box<dyn Reflect>,
}

impl DataAsset {
    /// The value as a `T` (None when the file holds another type).
    pub fn get<T: Any>(&self) -> Option<&T> {
        self.value.downcast_ref::<T>()
    }
}

/// A field that points at a data asset file of type `T`, by its path relative
/// to the assets folder (empty: none). Saved in scenes as `(path: "...")`;
/// the Inspector shows an object field that only takes files of type `T`.
#[derive(Reflect)]
#[reflect(Default, Clone, Debug, PartialEq, DataRef)]
pub struct DataRef<T: TypePath + Send + Sync + 'static> {
    #[reflect(@crate::AssetField::DataAsset)]
    pub path: String,
    #[reflect(ignore)]
    marker: PhantomData<fn() -> T>,
}

impl<T: TypePath + Send + Sync + 'static> DataRef<T> {
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into(), marker: PhantomData }
    }

    /// No file named.
    pub fn is_none(&self) -> bool {
        self.path.trim().is_empty()
    }

    /// Does this point at `path` (as [`DataAssetChanged`] names it)?
    pub fn is(&self, path: &str) -> bool {
        !self.is_none() && key(&self.path) == key(path)
    }

    /// The file's value, once it is loaded (ask [`DataAssetHandles::load`]
    /// for it first; [`DataAssetChanged`] says when it arrives).
    pub fn get<'a>(&self, handles: &DataAssetHandles, assets: &'a Assets<DataAsset>) -> Option<&'a T> {
        handles.get(assets, &self.path)?.get::<T>()
    }
}

impl<T: TypePath + Send + Sync + 'static> Default for DataRef<T> {
    fn default() -> Self {
        Self::new("")
    }
}

impl<T: TypePath + Send + Sync + 'static> Clone for DataRef<T> {
    fn clone(&self) -> Self {
        Self::new(self.path.clone())
    }
}

impl<T: TypePath + Send + Sync + 'static> PartialEq for DataRef<T> {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl<T: TypePath + Send + Sync + 'static> std::fmt::Debug for DataRef<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DataRef<{}>({:?})", T::short_type_path(), self.path)
    }
}

/// Type data of every `DataRef<T>`: which data type it takes, and its path
/// without knowing `T` (the editor's object field uses it).
#[derive(Clone)]
pub struct ReflectDataRef {
    /// `T`'s full type path.
    pub data_type: &'static str,
    path_ref: fn(&dyn Any) -> Option<&String>,
    path_mut: fn(&mut dyn Any) -> Option<&mut String>,
}

impl ReflectDataRef {
    pub fn path<'a>(&self, value: &'a dyn Any) -> Option<&'a String> {
        (self.path_ref)(value)
    }

    pub fn path_mut<'a>(&self, value: &'a mut dyn Any) -> Option<&'a mut String> {
        (self.path_mut)(value)
    }
}

impl<T: TypePath + Send + Sync + 'static> FromType<DataRef<T>> for ReflectDataRef {
    fn from_type() -> Self {
        Self {
            data_type: T::type_path(),
            path_ref: |v| v.downcast_ref::<DataRef<T>>().map(|r| &r.path),
            path_mut: |v| v.downcast_mut::<DataRef<T>>().map(|r| &mut r.path),
        }
    }
}

/// One registered data asset type.
#[derive(Clone, Debug)]
pub struct DataAssetTypeInfo {
    pub type_id: TypeId,
    /// Full type path, e.g. `arena_test::rules::ArenaTuning`.
    pub type_path: String,
    /// Short name, e.g. `ArenaTuning` (the Create menu's item).
    pub name: String,
}

/// The types that can be data asset files (registered with
/// [`DataAssetAppExt::register_data_asset`]).
#[derive(Resource, Default, Clone, Debug)]
pub struct DataAssetTypes {
    pub entries: Vec<DataAssetTypeInfo>,
}

impl DataAssetTypes {
    /// By short name or full type path (case-insensitive).
    pub fn find(&self, name: &str) -> Option<&DataAssetTypeInfo> {
        let n = name.trim();
        self.entries
            .iter()
            .find(|e| e.type_path == n || e.name == n)
            .or_else(|| self.entries.iter().find(|e| e.type_path.eq_ignore_ascii_case(n) || e.name.eq_ignore_ascii_case(n)))
    }
}

pub trait DataAssetAppExt {
    /// Let `T` be saved as a data asset file (`*.asset.ron`), created from the
    /// Assets panel and pointed at by `DataRef<T>` fields.
    fn register_data_asset<T>(&mut self) -> &mut Self
    where
        T: Reflect + FromReflect + TypePath + GetTypeRegistration + Default;
}

impl DataAssetAppExt for App {
    fn register_data_asset<T>(&mut self) -> &mut Self
    where
        T: Reflect + FromReflect + TypePath + GetTypeRegistration + Default,
    {
        self.register_type::<T>()
            .register_type_data::<T, ReflectDefault>()
            .register_type::<DataRef<T>>()
            .init_resource::<DataAssetTypes>();
        let mut types = self.world_mut().resource_mut::<DataAssetTypes>();
        if !types.entries.iter().any(|e| e.type_id == TypeId::of::<T>()) {
            types.entries.push(DataAssetTypeInfo {
                type_id: TypeId::of::<T>(),
                type_path: T::type_path().to_string(),
                name: T::short_type_path().to_string(),
            });
        }
        self
    }
}

/// A path as files and events name it: forward slashes, no `assets/`.
pub fn key(path: &str) -> String {
    let p = path.trim().replace('\\', "/");
    p.strip_prefix("assets/").map(str::to_string).unwrap_or(p)
}

/// The data asset files in use, by path: their handles keep them loaded.
#[derive(Resource, Default)]
pub struct DataAssetHandles {
    by_path: HashMap<String, Handle<DataAsset>>,
}

impl DataAssetHandles {
    /// Start loading `path` (once; later calls return the same handle). None
    /// for an empty path.
    pub fn load(&mut self, server: &AssetServer, path: &str) -> Option<Handle<DataAsset>> {
        let k = key(path);
        if k.is_empty() {
            return None;
        }
        Some(self.by_path.entry(k).or_insert_with_key(|k| server.load(k.clone())).clone())
    }

    pub fn handle(&self, path: &str) -> Option<&Handle<DataAsset>> {
        self.by_path.get(&key(path))
    }

    /// The loaded file at `path` (None until it is loaded, or when nothing
    /// asked for it).
    pub fn get<'a>(&self, assets: &'a Assets<DataAsset>, path: &str) -> Option<&'a DataAsset> {
        assets.get(self.handle(path)?)
    }
}

/// A data asset file loaded or changed (hot reload of an edited file, an
/// Inspector edit). `path` is relative to the assets folder, forward slashes.
#[derive(Event, Clone, Debug)]
pub struct DataAssetChanged {
    pub path: String,
}

/// Asset events → [`DataAssetChanged`] (runs while editing too).
fn announce_changes(mut events: MessageReader<AssetEvent<DataAsset>>, server: Res<AssetServer>, mut commands: Commands) {
    for ev in events.read() {
        let (AssetEvent::LoadedWithDependencies { id } | AssetEvent::Modified { id }) = ev else { continue };
        if let Some(path) = server.get_path(*id) {
            commands.trigger(DataAssetChanged { path: key(&path.path().to_string_lossy()) });
        }
    }
}

// ---- the file -----------------------------------------------------------------------

/// A value of a registered type as data asset text (`{ "<type path>": ( ... ) }`).
pub fn write_data(value: &dyn PartialReflect, registry: &TypeRegistry) -> Result<String, String> {
    let processor = HandleSerializeProcessor { ephemeral_handle_behavior: EphemeralHandleBehavior::Warn };
    let mut text = ron::ser::to_string_pretty(&ReflectSerializer::with_processor(value, registry, &processor), scene_format::pretty())
        .map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(text)
}

/// A data asset file read.
pub struct ReadData {
    pub type_path: String,
    /// A real value of the type.
    pub value: Box<dyn Reflect>,
    /// Fields dropped or defaulted on the way (warnings).
    pub notes: Vec<String>,
}

/// Read data asset text: the type it names must be registered; missing
/// fields take their defaults, unknown ones are dropped (see `notes`).
pub fn read_data(text: &str, registry: &TypeRegistry, load_from_path: &mut dyn LoadFromPath) -> Result<ReadData, String> {
    let entries = scene_format::raw_entries(text)?;
    let [(type_path, value)] = entries.as_slice() else {
        return Err(format!("a data asset file holds one value ({{ \"<type path>\": ( ... ) }}), this one has {}", entries.len()));
    };
    let reg = registry
        .get_with_type_path(type_path)
        .ok_or_else(|| format!("{type_path} is not a type of this program (the game that defines it isn't loaded)"))?;
    let read = scene_format::read_value(value, reg, registry, load_from_path)?;
    let value = read
        .value
        .try_into_reflect()
        .ok()
        .filter(|v| v.as_any().type_id() == reg.type_id())
        .ok_or_else(|| format!("the value could not be turned into a {type_path}"))?;
    let mut notes = read.dropped;
    notes.extend(read.defaulted.into_iter().map(|d| format!("missing field `{d}` took its default")));
    Ok(ReadData { type_path: type_path.clone(), value, notes })
}

/// The type a data asset text names (its first key), without reading the value.
pub fn type_of_text(text: &str) -> Option<String> {
    scene_format::raw_entries(text).ok()?.into_iter().next().map(|(k, _)| k)
}

/// Loads `*.asset.ron` files of any registered type.
#[derive(TypePath)]
pub struct DataAssetLoader {
    registry: TypeRegistryArc,
}

impl FromWorld for DataAssetLoader {
    fn from_world(world: &mut World) -> Self {
        Self { registry: world.resource::<AppTypeRegistry>().0.clone() }
    }
}

impl AssetLoader for DataAssetLoader {
    type Asset = DataAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<DataAsset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let what = load_context.path().to_string();
        let registry = self.registry.read();
        let read = read_data(text, &registry, load_context).map_err(|e| std::io::Error::other(format!("{what}: {e}")))?;
        for n in &read.notes {
            warn!("{what}: {n}");
        }
        Ok(DataAsset { type_path: read.type_path, value: read.value })
    }

    fn extensions(&self) -> &[&str] {
        &[DATA_ASSET_EXTENSION]
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_asset::<DataAsset>()
        .init_asset_loader::<DataAssetLoader>()
        .init_resource::<DataAssetTypes>()
        .init_resource::<DataAssetHandles>()
        .add_systems(PreUpdate, announce_changes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetPath, UntypedHandle};

    struct NoLoads;
    impl LoadFromPath for NoLoads {
        fn load_from_path_erased(&mut self, _: TypeId, path: AssetPath<'static>) -> UntypedHandle {
            panic!("no asset loads in these tests ({path})")
        }
    }

    #[derive(Reflect, Clone, Debug, PartialEq)]
    #[reflect(Default)]
    struct Weapon {
        name: String,
        damage: f32,
    }

    impl Default for Weapon {
        fn default() -> Self {
            Self { name: "Stick".into(), damage: 1.0 }
        }
    }

    #[derive(Reflect, Clone, Debug, PartialEq, Default)]
    #[reflect(Default)]
    struct Table {
        weapons: Vec<Weapon>,
        speed: f32,
    }

    #[derive(Component, Reflect, Default, Clone, Debug, PartialEq)]
    #[reflect(Component, Default)]
    struct Rules {
        table: DataRef<Table>,
    }

    fn app() -> App {
        let mut app = App::new();
        app.init_resource::<AppTypeRegistry>().register_data_asset::<Table>().register_type::<Rules>();
        app
    }

    #[test]
    fn data_assets_round_trip() {
        let app = app();
        let registry = app.world().resource::<AppTypeRegistry>().read();
        let table = Table { weapons: vec![Weapon { name: "Rifle".into(), damage: 7.0 }], speed: 6.5 };
        let text = write_data(&table, &registry).unwrap();
        assert!(text.starts_with("{\n  \"editor_runtime::data_asset::tests::Table\": (\n"), "{text}");
        assert_eq!(type_of_text(&text).as_deref(), Some(Table::type_path()));
        let read = read_data(&text, &registry, &mut NoLoads).unwrap();
        assert_eq!(read.value.downcast_ref::<Table>(), Some(&table));
        assert!(read.notes.is_empty());
        // Older file: no speed, a field the type dropped.
        let old = "{\"editor_runtime::data_asset::tests::Table\": (weapons: [(name: \"Rail\", damage: 30.0, heat: 2.0)])}";
        let read = read_data(old, &registry, &mut NoLoads).unwrap();
        let t = read.value.downcast_ref::<Table>().unwrap();
        assert_eq!(t.weapons[0], Weapon { name: "Rail".into(), damage: 30.0 });
        assert_eq!(t.speed, 0.0);
        assert!(read.notes.iter().any(|n| n.contains("heat")), "{:?}", read.notes);
        assert!(read_data("{\"nope::Thing\": ()}", &registry, &mut NoLoads).is_err());
    }

    #[test]
    fn data_refs_know_their_type_and_save_as_a_path() {
        let app = app();
        let types = app.world().resource::<DataAssetTypes>();
        assert_eq!(types.find("table").map(|t| t.type_path.as_str()), Some(Table::type_path()));
        let registry = app.world().resource::<AppTypeRegistry>().read();
        let reg = registry.get(TypeId::of::<DataRef<Table>>()).expect("registered with the data type");
        let info = reg.data::<ReflectDataRef>().expect("DataRef type data");
        assert_eq!(info.data_type, Table::type_path());
        let mut r = DataRef::<Table>::new("data\\t.asset.ron");
        assert_eq!(info.path(&r).map(String::as_str), Some("data\\t.asset.ron"));
        *info.path_mut(&mut r).unwrap() = "data/u.asset.ron".into();
        assert!(r.is("assets/data/u.asset.ron") && !r.is("data/t.asset.ron"));
        assert!(DataRef::<Table>::default().is_none() && !DataRef::<Table>::default().is(""));
        let rules = Rules { table: DataRef::new("data/u.asset.ron") };
        let ron = ron::to_string(&bevy::reflect::serde::TypedReflectSerializer::new(&rules, &registry)).unwrap();
        assert_eq!(ron, "(table:(path:\"data/u.asset.ron\"))");
        assert!(is_data_asset_file("data/Weapons.ASSET.ron") && !is_data_asset_file("x.scn.ron"));
    }
}
