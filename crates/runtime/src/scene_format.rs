//! Reading and writing scene files (`.scn.ron`) the forgiving way, like
//! Unity's serializer.
//!
//! Bevy's own scene deserializer stops at the first problem. This module reads
//! the same format (Bevy's dynamic-world RON) one component at a time:
//!
//! - **A component type the running program doesn't know** (a scene made in a
//!   game's editor, opened in the stock editor) is kept as its RON text in
//!   [`MissingComponents`] (Unity's "Missing (Mono Script)"). The Inspector
//!   shows it as a warning card, and [`write_world`] writes the text back
//!   unchanged, so opening and saving such a scene loses nothing. The same goes
//!   for prefab files ([`LenientWorldLoader`]) and the Play / undo snapshots,
//!   which are this text too.
//! - **A field the file lacks** takes its default (the type's `Default`, or the
//!   field type's), and **a field the type no longer has** is dropped with a
//!   warning. A value that still can't be read is kept as raw text like an
//!   unknown type, with the error, instead of failing the whole file.
//!
//! Files that load under Bevy's rules come out exactly as before: every
//! component is first read the strict way, and only a failure takes the
//! forgiving path. Writing produces Bevy's format byte for byte (same layout,
//! components sorted by type path).

use std::any::TypeId;
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, EphemeralHandleBehavior, HandleDeserializeProcessor, HandleSerializeProcessor, LoadContext, LoadFromPath};
use bevy::prelude::*;
use bevy::reflect::enums::VariantInfo;
use bevy::reflect::serde::{SerializationData, TypedReflectDeserializer, TypedReflectSerializer};
use bevy::reflect::{
    PartialReflect, ReflectDeserialize, ReflectFromReflect, ReflectRef, TypeInfo, TypeRegistration, TypeRegistry, TypeRegistryArc,
};
use bevy::world_serialization::serde::WorldMapSerializer;
use bevy::world_serialization::{DynamicEntity, DynamicWorld};
use ron::value::RawValue;
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeStruct};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

// ---- components kept as text ------------------------------------------------

/// The components of a scene object that the running program could not turn
/// into real components, kept as the file's text (Unity's "Missing (Mono
/// Script)"). One per object, holding all of them; saving writes each one back
/// as it was, under its own type path. Shown in the Inspector as warning cards.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, Clone, PartialEq)]
pub struct MissingComponents {
    pub entries: Vec<MissingComponent>,
}

/// One component kept as text (see [`MissingComponents`]).
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub struct MissingComponent {
    /// The component's full type path, as the file names it.
    pub type_path: String,
    /// Its value: the file's RON text, written back as is.
    pub ron: String,
    pub reason: MissingReason,
}

/// Why a component is kept as text.
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum MissingReason {
    /// No type with this path is registered: the game that defines it isn't
    /// part of this program.
    #[default]
    UnknownType,
    /// The type is known but this value could not be read (the error).
    Unreadable(String),
    /// Its script was just made in the editor (Add Component > New Rust
    /// script) and has not been compiled: the type exists once the game
    /// code has built and the editor has reloaded with it. Only the editor
    /// gives this reason, to the entry it adds: the scene's text holds the
    /// type path and the value, so an entry read back from text before the
    /// reload (undo, a reopened scene) is an `UnknownType` until then.
    NotCompiledYet,
}

impl MissingComponent {
    /// A component of a script that was just created: its type path, and an
    /// empty value, which the scene reader turns into the type's defaults
    /// (every field the text lacks takes its default) once the type exists.
    pub fn not_compiled_yet(type_path: impl Into<String>) -> Self {
        Self { type_path: type_path.into(), ron: "()".into(), reason: MissingReason::NotCompiledYet }
    }

    /// The type's short name ("ArenaRules" for "arena_test::rules::ArenaRules").
    pub fn short_name(&self) -> &str {
        short_path(&self.type_path)
    }

    /// One line for the Inspector, the Console and `editor.entity`.
    pub fn explain(&self) -> String {
        match &self.reason {
            MissingReason::UnknownType => {
                format!("Missing component: {} - the game that defines it isn't loaded", self.type_path)
            }
            MissingReason::Unreadable(err) => format!("Missing component: {} - its saved value could not be read: {err}", self.type_path),
            MissingReason::NotCompiledYet => format!(
                "{}: its script was just created. It becomes a real component when the game code has compiled (Recompile) and the editor \
                 has reloaded (a compile error shows in the Console; fix it and compile again)",
                self.type_path
            ),
        }
    }
}

/// "ArenaRules" for "arena_test::rules::ArenaRules" (generics kept whole).
pub fn short_path(type_path: &str) -> &str {
    let head = type_path.split('<').next().unwrap_or(type_path);
    let cut = head.rfind("::").map(|i| i + 2).unwrap_or(0);
    &type_path[cut..]
}

/// How many components the given objects keep as text.
pub fn missing_count(world: &World, entities: &[Entity]) -> usize {
    entities.iter().filter_map(|e| world.get::<MissingComponents>(*e)).map(|m| m.entries.len()).sum()
}

// ---- reading ------------------------------------------------------------------

/// What reading a scene file met besides plain components.
#[derive(Clone, Debug, Default)]
pub struct ReadReport {
    /// Components kept as text, as "<type path> (<why>)".
    pub missing: Vec<String>,
    /// Unknown fields dropped and resources skipped (warnings).
    pub dropped: Vec<String>,
    /// Missing fields that took their default.
    pub defaulted: Vec<String>,
}

impl ReadReport {
    /// Log what happened while reading `what` (a file): one warning for the
    /// kept and dropped parts, one info line for the defaulted fields.
    pub fn log(&self, what: &str) {
        if !self.missing.is_empty() {
            warn!(
                "{what}: {} component(s) of types this program doesn't know (or can't read) are kept as Missing and saved back unchanged: {}",
                self.missing.len(),
                self.missing.join(", ")
            );
        }
        for d in &self.dropped {
            warn!("{what}: {d}");
        }
        if !self.defaulted.is_empty() {
            info!("{what}: fields missing from the file took their defaults: {}", self.defaulted.join(", "));
        }
    }
}

/// Read a scene file's text (Bevy's dynamic-world RON) into a [`DynamicWorld`],
/// keeping components it can't read as [`MissingComponents`] (see the module
/// docs). `load_from_path` loads the asset handles the file names. Fails only
/// when the text isn't a scene at all (a RON syntax error, a bad entity id).
pub fn read_world(text: &str, registry: &TypeRegistry, load_from_path: &mut dyn LoadFromPath) -> Result<(DynamicWorld, ReadReport), String> {
    let mut de = ron::de::Deserializer::from_str(text).map_err(|e| e.to_string())?;
    let raw = WorldSeed.deserialize(&mut de).map_err(|e| de.span_error(e).to_string())?;
    de.end().map_err(|e| de.span_error(e).to_string())?;
    let can_keep = registry.contains(TypeId::of::<MissingComponents>());
    let mut report = ReadReport::default();
    let mut resources = Vec::new();
    for (path, value) in raw.resources {
        match registry.get_with_type_path(&path) {
            Some(reg) => match read_value(value.get_ron(), reg, registry, load_from_path) {
                Ok(read) => {
                    note_fields(&mut report, &path, read.dropped, read.defaulted);
                    resources.push(read.value);
                }
                Err(e) => report.dropped.push(format!("resource {path} skipped: {e}")),
            },
            None => report.dropped.push(format!("resource {path} skipped: no such type in this program")),
        }
    }
    let mut entities = Vec::with_capacity(raw.entities.len());
    for (entity, list) in raw.entities {
        let mut components: Vec<Box<dyn PartialReflect>> = Vec::with_capacity(list.len());
        let mut kept: Vec<MissingComponent> = Vec::new();
        let mut seen: HashSet<TypeId> = HashSet::new();
        for (path, value) in list {
            let text = value.get_ron();
            let Some(reg) = registry.get_with_type_path(&path) else {
                kept.push(MissingComponent { type_path: path, ron: text.to_string(), reason: MissingReason::UnknownType });
                continue;
            };
            if !seen.insert(reg.type_id()) {
                report.dropped.push(format!("entity {entity}: a second {path} skipped"));
                continue;
            }
            match read_value(text, reg, registry, load_from_path) {
                Ok(read) => {
                    note_fields(&mut report, &path, read.dropped, read.defaulted);
                    components.push(read.value);
                }
                Err(e) => kept.push(MissingComponent { type_path: path, ron: text.to_string(), reason: MissingReason::Unreadable(e) }),
            }
        }
        if !kept.is_empty() {
            if !can_keep {
                let names: Vec<&str> = kept.iter().map(|k| k.type_path.as_str()).collect();
                return Err(format!("entity {entity}: unknown or unreadable components {}", names.join(", ")));
            }
            for k in &kept {
                report.missing.push(match &k.reason {
                    MissingReason::UnknownType => format!("{} (unknown type)", k.type_path),
                    MissingReason::Unreadable(e) => format!("{} ({e})", k.type_path),
                    // (The reader gives the two reasons above; this one is the editor's.)
                    MissingReason::NotCompiledYet => format!("{} (not compiled yet)", k.type_path),
                });
            }
            // Re-reading a file with entries of this type kept already: one
            // list (the entries the file named directly come first).
            if let Some(i) = components
                .iter()
                .position(|c| c.get_represented_type_info().map(|t| t.type_id()) == Some(TypeId::of::<MissingComponents>()))
            {
                let mut old = components.remove(i);
                if let Some(m) = old.try_downcast_mut::<MissingComponents>() {
                    kept.append(&mut m.entries);
                }
            }
            components.push(Box::new(MissingComponents { entries: kept }));
        }
        entities.push(DynamicEntity { entity, components });
    }
    Ok((DynamicWorld { resources, entities }, report))
}

fn note_fields(report: &mut ReadReport, path: &str, dropped: Vec<String>, defaulted: Vec<String>) {
    let short = short_path(path);
    report.dropped.extend(dropped.into_iter().map(|d| format!("{short}: {d}")));
    report.defaulted.extend(defaulted.into_iter().map(|d| format!("{short}.{d}")));
}

/// A value read from RON text, with what the forgiving path changed.
pub struct ReadValue {
    pub value: Box<dyn PartialReflect>,
    /// Unknown fields that were dropped ("unknown field `x` dropped").
    pub dropped: Vec<String>,
    /// Missing fields that took their default ("stats.jump").
    pub defaulted: Vec<String>,
}

/// Read one value of the registered type from RON text: the strict way first
/// (exactly what Bevy's scene reader does), then, when that fails, with the
/// fields the type no longer has dropped and the missing ones filled with
/// their defaults. Errors when neither works.
pub fn read_value(
    text: &str,
    registration: &TypeRegistration,
    registry: &TypeRegistry,
    load_from_path: &mut dyn LoadFromPath,
) -> Result<ReadValue, String> {
    let strict = deserialize_typed(text, registration, registry, load_from_path);
    if let Ok(value) = &strict {
        if let Some(value) = concrete(&**value, registration) {
            return Ok(ReadValue { value, dropped: Vec::new(), defaulted: Vec::new() });
        }
        // A type without FromReflect stays a dynamic value, as in Bevy.
        if registration.data::<ReflectFromReflect>().is_none() {
            return strict.map(|value| ReadValue { value, dropped: Vec::new(), defaulted: Vec::new() });
        }
    }
    let mut fix = Fix { registry, dropped: Vec::new(), defaulted: Vec::new() };
    let repaired = parse_ron(text).map(|tree| fix.value(tree, registration.type_id(), "").to_text());
    if let Ok(repaired) = repaired
        && let Ok(value) = deserialize_typed(&repaired, registration, registry, load_from_path)
        && let Some(value) = concrete(&*value, registration)
    {
        return Ok(ReadValue { value, dropped: fix.dropped, defaulted: fix.defaulted });
    }
    match strict {
        // It reads but doesn't convert (as before this module): Bevy's
        // fallbacks (Default + apply) take it from here.
        Ok(value) => Ok(ReadValue { value, dropped: Vec::new(), defaulted: Vec::new() }),
        Err(e) => Err(e),
    }
}

fn deserialize_typed(
    text: &str,
    registration: &TypeRegistration,
    registry: &TypeRegistry,
    load_from_path: &mut dyn LoadFromPath,
) -> Result<Box<dyn PartialReflect>, String> {
    let mut de = ron::de::Deserializer::from_str(text).map_err(|e| e.to_string())?;
    let mut processor = HandleDeserializeProcessor { load_from_path };
    let value = TypedReflectDeserializer::with_processor(registration, registry, &mut processor)
        .deserialize(&mut de)
        .map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(value)
}

/// The value as its real type (Bevy's scene reader does this too).
fn concrete(value: &dyn PartialReflect, registration: &TypeRegistration) -> Option<Box<dyn PartialReflect>> {
    registration.data::<ReflectFromReflect>()?.from_reflect(value).map(PartialReflect::into_partial_reflect)
}

// ---- the file's layout, values kept as text ------------------------------------

type RawEntries<'a> = Vec<(String, &'a RawValue)>;

struct RawWorld<'a> {
    resources: RawEntries<'a>,
    entities: Vec<(Entity, RawEntries<'a>)>,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum WorldField {
    Resources,
    Entities,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum EntityField {
    Components,
}

struct WorldSeed;

impl<'de> DeserializeSeed<'de> for WorldSeed {
    type Value = RawWorld<'de>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_struct("World", &["resources", "entities"], WorldVisitor)
    }
}

struct WorldVisitor;

impl<'de> Visitor<'de> for WorldVisitor {
    type Value = RawWorld<'de>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a scene: (resources: {..}, entities: {..})")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let resources = seq.next_element_seed(RawMapSeed)?.unwrap_or_default();
        let entities = seq.next_element_seed(EntitiesSeed)?.ok_or_else(|| <A::Error as serde::de::Error>::missing_field("entities"))?;
        Ok(RawWorld { resources, entities })
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut resources = None;
        let mut entities = None;
        while let Some(key) = map.next_key()? {
            match key {
                WorldField::Resources => resources = Some(map.next_value_seed(RawMapSeed)?),
                WorldField::Entities => entities = Some(map.next_value_seed(EntitiesSeed)?),
            }
        }
        let entities = entities.ok_or_else(|| <A::Error as serde::de::Error>::missing_field("entities"))?;
        Ok(RawWorld { resources: resources.unwrap_or_default(), entities })
    }
}

struct EntitiesSeed;

impl<'de> DeserializeSeed<'de> for EntitiesSeed {
    type Value = Vec<(Entity, RawEntries<'de>)>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(EntitiesVisitor)
    }
}

struct EntitiesVisitor;

impl<'de> Visitor<'de> for EntitiesVisitor {
    type Value = Vec<(Entity, RawEntries<'de>)>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a map of entities")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(entity) = map.next_key::<Entity>()? {
            out.push((entity, map.next_value_seed(EntitySeed)?));
        }
        Ok(out)
    }
}

struct EntitySeed;

impl<'de> DeserializeSeed<'de> for EntitySeed {
    type Value = RawEntries<'de>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_struct("Entity", &["components"], EntityVisitor)
    }
}

struct EntityVisitor;

impl<'de> Visitor<'de> for EntityVisitor {
    type Value = RawEntries<'de>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an entity: (components: {..})")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        seq.next_element_seed(RawMapSeed)?.ok_or_else(|| <A::Error as serde::de::Error>::missing_field("components"))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut components = None;
        while let Some(EntityField::Components) = map.next_key()? {
            components = Some(map.next_value_seed(RawMapSeed)?);
        }
        components.ok_or_else(|| <A::Error as serde::de::Error>::missing_field("components"))
    }
}

/// A map of type paths to values, each value kept as its RON text.
pub(crate) struct RawMapSeed;

impl<'de> DeserializeSeed<'de> for RawMapSeed {
    type Value = RawEntries<'de>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(RawMapVisitor)
    }
}

struct RawMapVisitor;

impl<'de> Visitor<'de> for RawMapVisitor {
    type Value = RawEntries<'de>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a map of type paths to values")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            let value: &'de RawValue = map.next_value()?;
            out.push((key, value));
        }
        Ok(out)
    }
}

/// The `{ "<type path>": <value>, ... }` entries of a RON text, values as text
/// (a data asset file, see `data_asset`).
pub(crate) fn raw_entries(text: &str) -> Result<Vec<(String, &str)>, String> {
    let mut de = ron::de::Deserializer::from_str(text).map_err(|e| e.to_string())?;
    let entries = RawMapSeed.deserialize(&mut de).map_err(|e| de.span_error(e).to_string())?;
    de.end().map_err(|e| de.span_error(e).to_string())?;
    Ok(entries.into_iter().map(|(k, v)| (k, v.get_ron())).collect())
}

// ---- writing --------------------------------------------------------------------

/// Bevy's scene layout (two-space indent, `\n` line ends), as
/// `DynamicWorld::serialize` writes it.
pub(crate) fn pretty() -> ron::ser::PrettyConfig {
    ron::ser::PrettyConfig::default().indentor("  ".to_string()).new_line("\n".to_string())
}

/// Write a [`DynamicWorld`] as scene text: Bevy's format byte for byte, with
/// the components kept in [`MissingComponents`] written back under their own
/// type paths, as the file they came from had them.
pub fn write_world(world: &DynamicWorld, registry: &TypeRegistry) -> Result<String, String> {
    ron::ser::to_string_pretty(&WorldOut { world, registry }, pretty()).map_err(|e| e.to_string())
}

struct WorldOut<'a> {
    world: &'a DynamicWorld,
    registry: &'a TypeRegistry,
}

impl Serialize for WorldOut<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("World", 2)?;
        state.serialize_field("resources", &WorldMapSerializer { entries: &self.world.resources, registry: self.registry })?;
        state.serialize_field("entities", &EntitiesOut { entities: &self.world.entities, registry: self.registry })?;
        state.end()
    }
}

struct EntitiesOut<'a> {
    entities: &'a [DynamicEntity],
    registry: &'a TypeRegistry,
}

impl Serialize for EntitiesOut<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_map(Some(self.entities.len()))?;
        for entity in self.entities {
            state.serialize_entry(&entity.entity, &EntityOut { components: &entity.components, registry: self.registry })?;
        }
        state.end()
    }
}

struct EntityOut<'a> {
    components: &'a [Box<dyn PartialReflect>],
    registry: &'a TypeRegistry,
}

impl Serialize for EntityOut<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("Entity", 1)?;
        state.serialize_field("components", &ComponentsOut { components: self.components, registry: self.registry })?;
        state.end()
    }
}

struct ComponentsOut<'a> {
    components: &'a [Box<dyn PartialReflect>],
    registry: &'a TypeRegistry,
}

enum Out<'a> {
    Typed(&'a dyn PartialReflect),
    Raw(String),
}

impl Serialize for ComponentsOut<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let missing_id = TypeId::of::<MissingComponents>();
        let mut entries: Vec<(String, Out)> = Vec::with_capacity(self.components.len());
        for c in self.components {
            let Some(info) = c.get_represented_type_info() else {
                return Err(<S::Error as serde::ser::Error>::custom("a component without type information"));
            };
            if info.type_id() != missing_id {
                entries.push((info.type_path().to_string(), Out::Typed(c.as_partial_reflect())));
                continue;
            }
            let kept = match c.try_downcast_ref::<MissingComponents>() {
                Some(m) => m.clone(),
                None => MissingComponents::from_reflect(c.as_partial_reflect())
                    .ok_or_else(|| <S::Error as serde::ser::Error>::custom("unreadable MissingComponents"))?,
            };
            for k in kept.entries {
                entries.push((k.type_path, Out::Raw(k.ron)));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let processor = HandleSerializeProcessor { ephemeral_handle_behavior: EphemeralHandleBehavior::Warn };
        let mut state = serializer.serialize_map(Some(entries.len()))?;
        for (path, value) in &entries {
            match value {
                Out::Typed(v) => state.serialize_entry(path, &TypedReflectSerializer::with_processor(*v, self.registry, &processor))?,
                Out::Raw(text) => {
                    let raw = RawValue::from_ron(text)
                        .map_err(|e| <S::Error as serde::ser::Error>::custom(format!("the kept text of {path} is not valid RON: {e}")))?;
                    state.serialize_entry(path, raw)?
                }
            }
        }
        state.end()
    }
}

// ---- prefabs loaded as assets ---------------------------------------------------

/// Bevy's scene asset loader (`.scn` / `.scn.ron`, what prefab instances
/// spawn), reading the forgiving way ([`read_world`]). Registered after
/// Bevy's, so it is the one used.
#[derive(TypePath)]
pub struct LenientWorldLoader {
    registry: TypeRegistryArc,
}

impl FromWorld for LenientWorldLoader {
    fn from_world(world: &mut World) -> Self {
        Self { registry: world.resource::<AppTypeRegistry>().0.clone() }
    }
}

impl AssetLoader for LenientWorldLoader {
    type Asset = DynamicWorld;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<DynamicWorld, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let what = load_context.path().to_string();
        let registry = self.registry.read();
        let (world, report) = read_world(text, &registry, load_context).map_err(|e| std::io::Error::other(format!("{what}: {e}")))?;
        report.log(&what);
        Ok(world)
    }

    fn extensions(&self) -> &[&str] {
        &["scn", "scn.ron"]
    }
}

// ---- a RON value as a tree, to drop and fill fields --------------------------------

/// A RON value, parsed just far enough to see its structs' fields.
#[derive(Clone, Debug)]
enum Ron<'a> {
    /// `(a: 1, b: 2)`, or `Name(a: 1)` (a named struct or a struct variant).
    Struct(Option<&'a str>, Vec<(&'a str, Ron<'a>)>),
    /// `(1, 2)`, `Name(1)`, `Some(1)`, `()`.
    Tuple(Option<&'a str>, Vec<Ron<'a>>),
    List(Vec<Ron<'a>>),
    Map(Vec<(Ron<'a>, Ron<'a>)>),
    /// Anything else, as written (a number, string, bool, unit variant…), or
    /// a default value's text.
    Atom(Cow<'a, str>),
}

impl Ron<'_> {
    fn to_text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Ron::Struct(name, fields) => {
                out.push_str(name.unwrap_or(""));
                out.push('(');
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(k);
                    out.push_str(": ");
                    v.write(out);
                }
                out.push(')');
            }
            Ron::Tuple(name, items) => {
                out.push_str(name.unwrap_or(""));
                out.push('(');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    v.write(out);
                }
                out.push(')');
            }
            Ron::List(items) => {
                out.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Ron::Map(entries) => {
                out.push('{');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    k.write(out);
                    out.push_str(": ");
                    v.write(out);
                }
                out.push('}');
            }
            Ron::Atom(text) => out.push_str(text),
        }
    }
}

fn parse_ron(text: &str) -> Result<Ron<'_>, String> {
    let mut p = RonParser { s: text, i: 0 };
    let v = p.value()?;
    p.ws();
    if p.i < p.s.len() {
        return Err(format!("unexpected text at byte {}", p.i));
    }
    Ok(v)
}

struct RonParser<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> RonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.as_bytes().get(self.i).copied()
    }

    fn peek_at(&self, k: usize) -> Option<u8> {
        self.s.as_bytes().get(self.i + k).copied()
    }

    /// Skip whitespace and comments (`//` lines, nested `/* */` blocks).
    fn ws(&mut self) {
        loop {
            match (self.peek(), self.peek_at(1)) {
                (Some(c), _) if c.is_ascii_whitespace() => self.i += 1,
                (Some(b'/'), Some(b'/')) => {
                    while let Some(c) = self.peek() {
                        self.i += 1;
                        if c == b'\n' {
                            break;
                        }
                    }
                }
                (Some(b'/'), Some(b'*')) => {
                    self.i += 2;
                    let mut depth = 1;
                    while depth > 0 && self.i < self.s.len() {
                        match (self.peek(), self.peek_at(1)) {
                            (Some(b'/'), Some(b'*')) => {
                                depth += 1;
                                self.i += 2;
                            }
                            (Some(b'*'), Some(b'/')) => {
                                depth -= 1;
                                self.i += 2;
                            }
                            _ => self.i += 1,
                        }
                    }
                }
                _ => return,
            }
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), String> {
        self.ws();
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' at byte {}", c as char, self.i))
        }
    }

    /// An identifier (`speed`, `Some`, `r#type`), or None (nothing consumed).
    fn ident(&mut self) -> Option<&'a str> {
        let start = self.i;
        let mut j = self.i;
        let b = self.s.as_bytes();
        if b.get(j) == Some(&b'r') && b.get(j + 1) == Some(&b'#') && b.get(j + 2).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
            j += 2;
        }
        if !b.get(j).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
            return None;
        }
        while b.get(j).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
            j += 1;
        }
        self.i = j;
        Some(&self.s[start..j])
    }

    /// A quoted string (escapes skipped), from its opening quote.
    fn quoted(&mut self) -> Result<(), String> {
        self.i += 1;
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                b'\\' => self.i += 1,
                b'"' => return Ok(()),
                _ => {}
            }
        }
        Err("unterminated string".into())
    }

    /// A raw string `r#"…"#` from its `r`.
    fn raw_string(&mut self) -> Result<(), String> {
        self.i += 1;
        let mut hashes = 0;
        while self.peek() == Some(b'#') {
            hashes += 1;
            self.i += 1;
        }
        if self.peek() != Some(b'"') {
            return Err(format!("bad raw string at byte {}", self.i));
        }
        self.i += 1;
        let close: String = std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
        match self.s[self.i..].find(&close) {
            Some(k) => {
                self.i += k + close.len();
                Ok(())
            }
            None => Err("unterminated raw string".into()),
        }
    }

    /// The text from `start` to here, as written.
    fn atom(&self, start: usize) -> Ron<'a> {
        Ron::Atom(Cow::Borrowed(&self.s[start..self.i]))
    }

    fn value(&mut self) -> Result<Ron<'a>, String> {
        self.ws();
        let start = self.i;
        match self.peek() {
            None => Err("unexpected end of text".into()),
            Some(b'(') => self.paren(None),
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                loop {
                    self.ws();
                    if self.peek() == Some(b']') {
                        self.i += 1;
                        return Ok(Ron::List(items));
                    }
                    items.push(self.value()?);
                    self.comma_or(b']')?;
                }
            }
            Some(b'{') => {
                self.i += 1;
                let mut entries = Vec::new();
                loop {
                    self.ws();
                    if self.peek() == Some(b'}') {
                        self.i += 1;
                        return Ok(Ron::Map(entries));
                    }
                    let k = self.value()?;
                    self.expect(b':')?;
                    let v = self.value()?;
                    entries.push((k, v));
                    self.comma_or(b'}')?;
                }
            }
            Some(b'"') => {
                self.quoted()?;
                Ok(self.atom(start))
            }
            Some(b'\'') => {
                // A char: 'a', '\'', '\u{1F600}'.
                self.i += 1;
                while let Some(c) = self.peek() {
                    self.i += 1;
                    match c {
                        b'\\' => self.i += 1,
                        b'\'' => break,
                        _ => {}
                    }
                }
                Ok(self.atom(start))
            }
            Some(b'r') if matches!(self.peek_at(1), Some(b'"')) || (self.peek_at(1) == Some(b'#') && matches!(self.peek_at(2), Some(b'"' | b'#'))) => {
                self.raw_string()?;
                Ok(self.atom(start))
            }
            Some(b'b') if matches!(self.peek_at(1), Some(b'"' | b'\'')) => {
                self.i += 1;
                if self.peek() == Some(b'"') {
                    self.quoted()?;
                } else {
                    self.i += 1;
                    while let Some(c) = self.peek() {
                        self.i += 1;
                        match c {
                            b'\\' => self.i += 1,
                            b'\'' => break,
                            _ => {}
                        }
                    }
                }
                Ok(self.atom(start))
            }
            Some(b'b') if self.peek_at(1) == Some(b'r') && matches!(self.peek_at(2), Some(b'"' | b'#')) => {
                self.i += 1;
                self.raw_string()?;
                Ok(self.atom(start))
            }
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                let name = self.ident().ok_or_else(|| format!("bad identifier at byte {start}"))?;
                let after = self.i;
                self.ws();
                if self.peek() == Some(b'(') {
                    return self.paren(Some(name));
                }
                self.i = after;
                Ok(Ron::Atom(Cow::Borrowed(name)))
            }
            Some(_) => {
                // A number (or another bare token): up to the next delimiter.
                while let Some(c) = self.peek() {
                    if c.is_ascii_whitespace() || matches!(c, b',' | b')' | b']' | b'}' | b':') || (c == b'/' && matches!(self.peek_at(1), Some(b'/' | b'*'))) {
                        break;
                    }
                    self.i += 1;
                }
                if self.i == start {
                    return Err(format!("unexpected '{}' at byte {start}", self.s[start..].chars().next().unwrap_or(' ')));
                }
                Ok(self.atom(start))
            }
        }
    }

    /// After an element: a comma, or the closing bracket (left for the caller).
    fn comma_or(&mut self, close: u8) -> Result<(), String> {
        self.ws();
        match self.peek() {
            Some(b',') => {
                self.i += 1;
                Ok(())
            }
            Some(c) if c == close => Ok(()),
            _ => Err(format!("expected ',' or '{}' at byte {}", close as char, self.i)),
        }
    }

    /// `( … )` after an optional name: a struct when it starts with `field:`.
    fn paren(&mut self, name: Option<&'a str>) -> Result<Ron<'a>, String> {
        self.i += 1;
        self.ws();
        let mark = self.i;
        let is_struct = self.ident().is_some() && {
            self.ws();
            self.peek() == Some(b':') && self.peek_at(1) != Some(b':')
        };
        self.i = mark;
        if is_struct {
            let mut fields = Vec::new();
            loop {
                self.ws();
                if self.peek() == Some(b')') {
                    self.i += 1;
                    return Ok(Ron::Struct(name, fields));
                }
                let key = self.ident().ok_or_else(|| format!("expected a field name at byte {}", self.i))?;
                self.expect(b':')?;
                fields.push((key, self.value()?));
                self.comma_or(b')')?;
            }
        }
        let mut items = Vec::new();
        loop {
            self.ws();
            if self.peek() == Some(b')') {
                self.i += 1;
                return Ok(Ron::Tuple(name, items));
            }
            items.push(self.value()?);
            self.comma_or(b')')?;
        }
    }
}

/// Drops the fields a type doesn't have and fills in the ones the text lacks,
/// guided by the type's reflection info.
struct Fix<'r> {
    registry: &'r TypeRegistry,
    dropped: Vec<String>,
    defaulted: Vec<String>,
}

/// The fields of a struct or a struct variant: (name, type), and whether the
/// field is never written (left alone).
struct FieldList {
    fields: Vec<(&'static str, TypeId, bool)>,
}

impl Fix<'_> {
    fn value<'a>(&mut self, node: Ron<'a>, type_id: TypeId, at: &str) -> Ron<'a> {
        let registry = self.registry;
        let Some(reg) = registry.get(type_id) else { return node };
        // A type with its own serde format (Vec3, Color's insides…): as written.
        if reg.data::<ReflectDeserialize>().is_some() {
            return node;
        }
        let skipped = reg.data::<SerializationData>();
        match (reg.type_info(), node) {
            (TypeInfo::Struct(info), Ron::Struct(name, fields)) => {
                let list = FieldList {
                    fields: info
                        .iter()
                        .enumerate()
                        .map(|(i, f)| (f.name(), f.type_id(), skipped.is_some_and(|s| s.is_field_skipped(i))))
                        .collect(),
                };
                let parent = reg.data::<ReflectDefault>().map(|d| d.default());
                Ron::Struct(name, self.fields(fields, &list, parent.as_deref(), at))
            }
            // `()`: a struct written with no fields.
            (TypeInfo::Struct(info), Ron::Tuple(name, items)) if items.is_empty() && info.field_len() > 0 => {
                let list = FieldList {
                    fields: info
                        .iter()
                        .enumerate()
                        .map(|(i, f)| (f.name(), f.type_id(), skipped.is_some_and(|s| s.is_field_skipped(i))))
                        .collect(),
                };
                let parent = reg.data::<ReflectDefault>().map(|d| d.default());
                Ron::Struct(name, self.fields(Vec::new(), &list, parent.as_deref(), at))
            }
            (TypeInfo::TupleStruct(info), Ron::Tuple(name, items)) => Ron::Tuple(
                name,
                items
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| match info.field_at(i) {
                        Some(f) => self.value(v, f.type_id(), &format!("{at}{i}.")),
                        None => v,
                    })
                    .collect(),
            ),
            (TypeInfo::Tuple(info), Ron::Tuple(name, items)) => Ron::Tuple(
                name,
                items
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| match info.field_at(i) {
                        Some(f) => self.value(v, f.type_id(), &format!("{at}{i}.")),
                        None => v,
                    })
                    .collect(),
            ),
            (TypeInfo::List(info), Ron::List(items)) => {
                let item = info.item_ty().id();
                Ron::List(items.into_iter().enumerate().map(|(i, v)| self.value(v, item, &format!("{at}{i}."))).collect())
            }
            (TypeInfo::Array(info), Ron::List(items)) => {
                let item = info.item_ty().id();
                Ron::List(items.into_iter().enumerate().map(|(i, v)| self.value(v, item, &format!("{at}{i}."))).collect())
            }
            (TypeInfo::Map(info), Ron::Map(entries)) => {
                let value = info.value_ty().id();
                Ron::Map(entries.into_iter().map(|(k, v)| (k, self.value(v, value, at))).collect())
            }
            (TypeInfo::Enum(info), Ron::Struct(Some(variant), fields)) => match info.variant(variant) {
                Some(VariantInfo::Struct(v)) => {
                    let list = FieldList { fields: v.iter().map(|f| (f.name(), f.type_id(), false)).collect() };
                    Ron::Struct(Some(variant), self.fields(fields, &list, None, &format!("{at}{variant}.")))
                }
                _ => Ron::Struct(Some(variant), fields),
            },
            (TypeInfo::Enum(info), Ron::Tuple(Some(variant), items)) => match info.variant(variant) {
                Some(VariantInfo::Tuple(v)) => Ron::Tuple(
                    Some(variant),
                    items
                        .into_iter()
                        .enumerate()
                        .map(|(i, x)| match v.field_at(i) {
                            Some(f) => self.value(x, f.type_id(), &format!("{at}{variant}.{i}.")),
                            None => x,
                        })
                        .collect(),
                ),
                _ => Ron::Tuple(Some(variant), items),
            },
            (_, node) => node,
        }
    }

    fn fields<'a>(&mut self, given: Vec<(&'a str, Ron<'a>)>, list: &FieldList, parent: Option<&dyn Reflect>, at: &str) -> Vec<(&'a str, Ron<'a>)> {
        let mut out = Vec::with_capacity(list.fields.len());
        for (name, node) in given {
            let bare = name.strip_prefix("r#").unwrap_or(name);
            match list.fields.iter().find(|(n, ..)| *n == bare) {
                Some((_, type_id, _)) => {
                    let fixed = self.value(node, *type_id, &format!("{at}{bare}."));
                    out.push((name, fixed));
                }
                None => self.dropped.push(format!("unknown field `{at}{bare}` dropped")),
            }
        }
        for (name, type_id, skipped) in &list.fields {
            if *skipped || out.iter().any(|(n, _)| n.strip_prefix("r#").unwrap_or(*n) == *name) {
                continue;
            }
            match self.default_text(name, *type_id, parent) {
                Some(text) => {
                    self.defaulted.push(format!("{at}{name}"));
                    out.push((*name, Ron::Atom(Cow::Owned(text))));
                }
                // Left out: reading fails and the value is kept as text.
                None => self.dropped.push(format!("field `{at}{name}` is missing and its type has no default")),
            }
        }
        out
    }

    /// RON text of a missing field's default: the parent type's default value's
    /// field, else the field type's own default (`None` for an `Option`).
    fn default_text(&self, name: &str, type_id: TypeId, parent: Option<&dyn Reflect>) -> Option<String> {
        let from_parent = parent.and_then(|p| match p.reflect_ref() {
            ReflectRef::Struct(s) => s.field(name).map(|f| self.to_ron(f)),
            _ => None,
        });
        if let Some(Some(text)) = from_parent {
            return Some(text);
        }
        let reg = self.registry.get(type_id)?;
        if let Some(d) = reg.data::<ReflectDefault>() {
            return self.to_ron(d.default().as_partial_reflect());
        }
        reg.type_info().type_path().starts_with("core::option::Option<").then(|| "None".to_string())
    }

    fn to_ron(&self, value: &dyn PartialReflect) -> Option<String> {
        let processor = HandleSerializeProcessor { ephemeral_handle_behavior: EphemeralHandleBehavior::Silent };
        ron::ser::to_string(&TypedReflectSerializer::with_processor(value, self.registry, &processor)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetPath, UntypedHandle};
    use bevy::ecs::entity::EntityHashMap;
    use bevy::world_serialization::{DynamicWorldBuilder, WorldFilter};

    /// The test values name no assets.
    struct NoLoads;
    impl LoadFromPath for NoLoads {
        fn load_from_path_erased(&mut self, _: TypeId, path: AssetPath<'static>) -> UntypedHandle {
            panic!("no asset loads in these tests ({path})")
        }
    }

    #[derive(Reflect, Clone, Debug, PartialEq)]
    struct Stats {
        speed: f32,
        jump: f32,
    }

    /// No `Default`: Bevy's FromReflect needs every field.
    #[derive(Component, Reflect, Clone, Debug, PartialEq)]
    #[reflect(Component)]
    struct Runner {
        stats: Stats,
        name: String,
    }

    #[derive(Component, Reflect, Clone, Debug, PartialEq)]
    #[reflect(Component, Default)]
    struct Hp {
        now: f32,
        max: f32,
    }

    impl Default for Hp {
        fn default() -> Self {
            Self { now: 10.0, max: 100.0 }
        }
    }

    fn registry() -> AppTypeRegistry {
        let registry = AppTypeRegistry::default();
        {
            let mut r = registry.write();
            r.register::<Name>();
            r.register::<Transform>();
            r.register::<MissingComponents>();
            r.register::<Runner>();
            r.register::<Hp>();
        }
        registry
    }

    fn read(text: &str, registry: &TypeRegistry) -> (DynamicWorld, ReadReport) {
        read_world(text, registry, &mut NoLoads).unwrap()
    }

    /// One entity's scene text, as Bevy writes it.
    fn bevy_text(registry: &AppTypeRegistry, bundle: impl Bundle) -> String {
        let mut world = World::new();
        world.insert_resource(registry.clone());
        let e = world.spawn(bundle).id();
        let allowed = [TypeId::of::<Name>(), TypeId::of::<Transform>(), TypeId::of::<Hp>(), TypeId::of::<Runner>()].into_iter().collect();
        let scene = DynamicWorldBuilder::from_world(&world, &registry.read())
            .with_component_filter(WorldFilter::Allowlist(allowed))
            .extract_entities([e].into_iter())
            .build();
        scene.serialize(&registry.read()).unwrap()
    }

    #[test]
    fn known_scenes_write_exactly_as_bevy_does() {
        let registry = registry();
        let text = bevy_text(&registry, (Name::new("Box"), Transform::from_xyz(1.0, 2.0, 3.0), Hp { now: 5.0, max: 7.0 }));
        let (scene, report) = read(&text, &registry.read());
        assert!(report.missing.is_empty() && report.dropped.is_empty() && report.defaulted.is_empty());
        assert_eq!(write_world(&scene, &registry.read()).unwrap(), text, "byte for byte");
    }

    #[test]
    fn unknown_components_are_kept_and_written_back_unchanged() {
        let registry = registry();
        let text = bevy_text(&registry, (Name::new("Box"), Transform::from_xyz(1.0, 2.0, 3.0), Hp { now: 5.0, max: 7.0 }));
        // The same file from a game whose Hp this program doesn't have.
        let foreign = text.replace(Hp::type_path(), "some_game::Hp");
        assert_ne!(foreign, text);
        let (scene, report) = read(&foreign, &registry.read());
        assert_eq!(report.missing, vec!["some_game::Hp (unknown type)".to_string()]);
        let kept = scene.entities[0].components.iter().find_map(|c| c.try_downcast_ref::<MissingComponents>()).unwrap();
        assert_eq!(kept.entries[0].type_path, "some_game::Hp");
        assert!(kept.entries[0].ron.contains("now: 5.0"));
        assert_eq!(write_world(&scene, &registry.read()).unwrap(), foreign, "written back as it was");

        // Through a world and back (load, then save): still unchanged.
        let mut world = World::new();
        world.insert_resource(registry.clone());
        let mut map = EntityHashMap::default();
        scene.write_to_world_with(&mut world, &mut map, &registry.read()).unwrap();
        let live = *map.values().next().unwrap();
        assert_eq!(missing_count(&world, &[live]), 1);
        let allowed = [TypeId::of::<Name>(), TypeId::of::<Transform>(), TypeId::of::<MissingComponents>()].into_iter().collect();
        let again = DynamicWorldBuilder::from_world(&world, &registry.read())
            .with_component_filter(WorldFilter::Allowlist(allowed))
            .extract_entities([live].into_iter())
            .build();
        let saved = write_world(&again, &registry.read()).unwrap();
        let id = |t: &str| t.lines().nth(3).map(str::to_string);
        assert_eq!(saved.replace(&id(&saved).unwrap(), &id(&foreign).unwrap()), foreign, "same text apart from the entity id");
    }

    #[test]
    fn a_missing_field_takes_its_default() {
        let registry = registry();
        let registry = registry.read();
        // Hp has Default: the missing max is Hp::default().max.
        let text = "(resources: {}, entities: {1: (components: {\"editor_runtime::scene_format::tests::Hp\": (now: 3.0)})})";
        let (scene, _) = read(text, &registry);
        let hp = scene.entities[0].components[0].try_downcast_ref::<Hp>().unwrap();
        assert_eq!(*hp, Hp { now: 3.0, max: 100.0 });
        // Runner has no Default (Bevy can't build it): the nested field takes f32's default.
        let text = "(resources: {}, entities: {1: (components: {\"editor_runtime::scene_format::tests::Runner\": (stats: (speed: 7.0), name: \"a\")})})";
        let (scene, report) = read(text, &registry);
        let runner = scene.entities[0].components[0].try_downcast_ref::<Runner>().expect("a real Runner");
        assert_eq!(*runner, Runner { stats: Stats { speed: 7.0, jump: 0.0 }, name: "a".into() });
        assert_eq!(report.defaulted, vec!["Runner.stats.jump".to_string()]);
    }

    /// What Add Component > New Rust script relies on: a component written
    /// with an empty value is the type's Default once the type is known.
    #[test]
    fn a_component_to_come_loads_as_its_default() {
        let registry = registry();
        let registry = registry.read();
        let to_come = MissingComponent::not_compiled_yet("editor_runtime::scene_format::tests::Hp");
        assert_eq!((to_come.ron.as_str(), to_come.short_name()), ("()", "Hp"));
        assert!(to_come.explain().contains("just created"), "{}", to_come.explain());
        let text = format!("(resources: {{}}, entities: {{1: (components: {{\"{}\": {}}})}})", to_come.type_path, to_come.ron);
        let (scene, report) = read(&text, &registry);
        assert!(report.missing.is_empty(), "{:?}", report.missing);
        let hp = scene.entities[0].components[0].try_downcast_ref::<Hp>().expect("a real Hp");
        assert_eq!(*hp, Hp::default());
    }

    #[test]
    fn unknown_fields_are_dropped_with_a_warning() {
        let registry = registry();
        let registry = registry.read();
        let text = "(resources: {}, entities: {1: (components: {\
            \"editor_runtime::scene_format::tests::Runner\": (stats: (speed: 7.0, jump: 1.0, colour: Red), name: \"a\", extra: [1, (x: 2)]),\
            \"editor_runtime::scene_format::tests::Hp\": (now: 1.0, max: 2.0, armour: 5.0),\
            })})";
        let (scene, report) = read(text, &registry);
        assert!(report.missing.is_empty());
        assert_eq!(report.dropped.len(), 3, "{:?}", report.dropped);
        assert!(report.dropped.iter().any(|d| d.contains("stats.colour")));
        let runner = scene.entities[0].components[0].try_downcast_ref::<Runner>().unwrap();
        assert_eq!(runner.stats, Stats { speed: 7.0, jump: 1.0 });
        let hp = scene.entities[0].components[1].try_downcast_ref::<Hp>().unwrap();
        assert_eq!(*hp, Hp { now: 1.0, max: 2.0 });
    }

    #[test]
    fn an_unreadable_value_is_kept_instead_of_failing_the_file() {
        let registry = registry();
        let registry = registry.read();
        let text = "(resources: {}, entities: {1: (components: {\
            \"bevy_ecs::name::Name\": \"ok\",\
            \"editor_runtime::scene_format::tests::Hp\": (now: \"lots\"),\
            })})";
        let (scene, report) = read(text, &registry);
        assert_eq!(report.missing.len(), 1);
        let kept = scene.entities[0].components.iter().find_map(|c| c.try_downcast_ref::<MissingComponents>()).unwrap();
        assert!(matches!(kept.entries[0].reason, MissingReason::Unreadable(_)));
        assert_eq!(kept.entries[0].ron, "(now: \"lots\")");
    }

    #[test]
    fn ron_trees_read_what_scenes_hold() {
        let text = "Srgba((red: 1.0, green: 0.5, blue: r#\"x\"#, alpha: 1.0)) // c\n";
        let tree = parse_ron(text).unwrap();
        assert_eq!(tree.to_text(), "Srgba((red: 1.0, green: 0.5, blue: r#\"x\"#, alpha: 1.0))");
        let t = parse_ron("{\"a\": [1, -2.5e3, 'c', Some((x: None))], 3: ()}").unwrap().to_text();
        assert_eq!(t, "{\"a\": [1, -2.5e3, 'c', Some((x: None))], 3: ()}");
        assert!(parse_ron("(a: 1").is_err());
        assert_eq!(short_path("a::b::Thing<c::D>"), "Thing<c::D>");
    }
}
