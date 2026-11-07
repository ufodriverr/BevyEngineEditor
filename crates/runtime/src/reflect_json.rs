//! Patching a reflected value's JSON with a partial one, shared by the
//! editor's API (`editor.set_component`) and scripts (`entity.set(..)`).
//!
//! The JSON is Bevy's reflect format (`TypedReflectSerializer`): structs are
//! objects, enum variants are `"Unit"` or `{"Variant": payload}`. A plain deep
//! merge breaks enums: patching `{"Srgba": ..}` with `{"LinearRgba": ..}`
//! would give one value with two variants. [`merge_typed`] follows the
//! reflected type instead: structs merge field by field, enums merge the
//! payload of the same variant or switch variant, `Option`s accept `null`, and
//! `Color` fields also accept "#rrggbb", CSS names and [r, g, b(, a)].
//!
//! Values cross into JSON with [`JsonSerializeProcessor`] and back with
//! [`JsonDeserializeProcessor`]: floats JSON can't hold are words, asset
//! handles their paths.

use std::any::TypeId;

use bevy::asset::{HandleDeserializeProcessor, HandleSerializeProcessor};
use bevy::prelude::*;
use bevy::reflect::enums::VariantInfo;
use bevy::reflect::serde::{ReflectDeserializerProcessor, ReflectSerializerProcessor};
use bevy::reflect::{PartialReflect, TypeInfo, TypeRegistration, TypeRegistry};
use serde_json::{Map, Value, json};

/// How a float JSON can't hold is written: "inf", "-inf" or "NaN".
fn float_word(f: f64) -> &'static str {
    if f.is_nan() {
        "NaN"
    } else if f > 0.0 {
        "inf"
    } else {
        "-inf"
    }
}

/// Writes reflected values as the editor's JSON (the API, scripts). A float
/// JSON can't hold (Bevy's `DepthOfField::max_depth` is infinite by default)
/// becomes "inf" / "-inf" / "NaN": serde_json would write `null`, which
/// can't be read back as a number, so such a component could not be added
/// or set through the API. With `handles`, asset handles are written as
/// their paths (Bevy's processor).
pub struct JsonSerializeProcessor {
    pub handles: Option<HandleSerializeProcessor>,
}

impl ReflectSerializerProcessor for JsonSerializeProcessor {
    fn try_serialize<S>(&self, value: &dyn PartialReflect, registry: &TypeRegistry, serializer: S) -> Result<Result<S::Ok, S>, S::Error>
    where
        S: serde::Serializer,
    {
        let float = value.try_downcast_ref::<f32>().map(|f| *f as f64).or_else(|| value.try_downcast_ref::<f64>().copied());
        if let Some(f) = float.filter(|f| !f.is_finite()) {
            return Ok(Ok(serializer.serialize_str(float_word(f))?));
        }
        match &self.handles {
            Some(h) => h.try_serialize(value, registry, serializer),
            None => Ok(Err(serializer)),
        }
    }
}

/// Reads the editor's JSON: floats also as "inf" / "-inf" / "NaN"
/// (any case, "infinity" too); with `handles`, asset paths are loaded.
pub struct JsonDeserializeProcessor<'a> {
    pub handles: Option<HandleDeserializeProcessor<'a>>,
}

impl ReflectDeserializerProcessor for JsonDeserializeProcessor<'_> {
    fn try_deserialize<'de, D>(
        &mut self,
        registration: &TypeRegistration,
        registry: &TypeRegistry,
        deserializer: D,
    ) -> Result<Result<Box<dyn PartialReflect>, D>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let t = registration.type_id();
        if t == TypeId::of::<f32>() {
            return Ok(Ok(Box::new(deserializer.deserialize_any(FloatVisitor)? as f32)));
        }
        if t == TypeId::of::<f64>() {
            return Ok(Ok(Box::new(deserializer.deserialize_any(FloatVisitor)?)));
        }
        match &mut self.handles {
            Some(h) => h.try_deserialize(registration, registry, deserializer),
            None => Ok(Err(deserializer)),
        }
    }
}

struct FloatVisitor;

impl serde::de::Visitor<'_> for FloatVisitor {
    type Value = f64;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a number, or \"inf\", \"-inf\" or \"NaN\"")
    }

    fn visit_f64<E>(self, v: f64) -> Result<f64, E> {
        Ok(v)
    }

    fn visit_i64<E>(self, v: i64) -> Result<f64, E> {
        Ok(v as f64)
    }

    fn visit_u64<E>(self, v: u64) -> Result<f64, E> {
        Ok(v as f64)
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<f64, E> {
        match v.trim().to_ascii_lowercase().as_str() {
            "inf" | "+inf" | "infinity" | "+infinity" => Ok(f64::INFINITY),
            "-inf" | "-infinity" => Ok(f64::NEG_INFINITY),
            "nan" => Ok(f64::NAN),
            _ => Err(E::invalid_value(serde::de::Unexpected::Str(v), &self)),
        }
    }
}

pub const COLOR_PATH: &str = "bevy_color::color::Color";

/// Serde type data Bevy leaves out. `Range<f32>` (a camera `Viewport`'s
/// `depth`) is registered without it, so a camera with a viewport (every
/// game camera the Game view shows) could not be written as JSON:
/// `editor.entity` showed it as null, `set_component` on it failed, and BRP
/// `world.query` skipped it.
pub fn register_serde_gaps(app: &mut App) {
    app.register_type::<std::ops::Range<f32>>()
        .register_type_data::<std::ops::Range<f32>, bevy::reflect::ReflectSerialize>()
        .register_type_data::<std::ops::Range<f32>, bevy::reflect::ReflectDeserialize>();
}
const ENTITY_PATH: &str = "bevy_ecs::entity::Entity";
const STRING_PATH: &str = "alloc::string::String";

/// An entity written as text: its id number (`Entity::to_bits`, what a
/// script's `.id` gives) or the "12v0" form the Hierarchy shows. Whether it
/// still exists is the caller's question. Shared by the editor API's entity
/// arguments and the HUD's `follow`.
pub fn parse_entity_ref(s: &str) -> Option<Entity> {
    let s = s.trim();
    if let Ok(bits) = s.parse::<u64>() {
        return Entity::try_from_bits(bits);
    }
    let (index, generation) = s.split_once('v')?;
    let index = bevy::ecs::entity::EntityIndex::from_raw_u32(index.parse().ok()?)?;
    let generation = bevy::ecs::entity::EntityGeneration::from_bits(generation.parse().ok()?);
    Some(Entity::from_index_and_generation(index, generation))
}

/// `{"entity": id}`: how scripts pass an entity (`this`, `find(..)`) in data.
fn entity_id(patch: &Value) -> Option<u64> {
    patch.as_object().filter(|o| o.len() == 1)?.get("entity")?.as_u64()
}

/// A value given in a friendlier form than the reflect format: a color as
/// "#rrggbb" / "red" / [r, g, b]; an entity (`{"entity": id}`) as the id
/// for an `Entity` field or its text for a `String` field (a HUD's `follow`).
fn shorthand(patch: &Value, info: &TypeInfo) -> Option<Value> {
    match info.type_path() {
        COLOR_PATH => color_shorthand(patch),
        ENTITY_PATH => entity_id(patch).map(|id| json!(id)),
        STRING_PATH => entity_id(patch).map(|id| json!(id.to_string())),
        _ => None,
    }
}

/// Parse a color: "#rrggbb[aa]", a CSS name ("red"), [r, g, b(, a)] in 0..1
/// (or 0..255), or {"r", "g", "b", "a"}.
pub fn json_color(v: &Value) -> Result<Color, String> {
    if let Some(s) = v.as_str() {
        let s = s.trim();
        if let Ok(c) = Srgba::hex(s.trim_start_matches('#')) {
            return Ok(c.into());
        }
        return named_color(s).ok_or_else(|| format!("unknown color '{s}' (use #rrggbb, a CSS name or [r,g,b])"));
    }
    if let Some(a) = v.as_array() {
        let f = |i: usize| a.get(i).and_then(|x| x.as_f64()).map(|x| x as f32);
        let (r, g, b) = (f(0).ok_or("bad color")?, f(1).ok_or("bad color")?, f(2).ok_or("bad color")?);
        let a = f(3).unwrap_or(1.0);
        let scale = if r > 1.0 || g > 1.0 || b > 1.0 { 255.0 } else { 1.0 };
        return Ok(Color::srgba(r / scale, g / scale, b / scale, a));
    }
    if let Some(o) = v.as_object() {
        let f = |k: &str| o.get(k).and_then(|x| x.as_f64()).map(|x| x as f32);
        return Ok(Color::srgba(f("r").unwrap_or(0.0), f("g").unwrap_or(0.0), f("b").unwrap_or(0.0), f("a").unwrap_or(1.0)));
    }
    Err(format!("expected a color, got {v}"))
}

fn named_color(name: &str) -> Option<Color> {
    use bevy::color::palettes::css;
    let c = match name.to_ascii_lowercase().replace([' ', '_'], "").as_str() {
        "red" => css::RED,
        "green" => css::LIME,
        "darkgreen" => css::GREEN,
        "blue" => css::BLUE,
        "yellow" => css::YELLOW,
        "orange" => css::ORANGE,
        "purple" => css::PURPLE,
        "pink" => css::PINK,
        "white" => css::WHITE,
        "black" => css::BLACK,
        "gray" | "grey" => css::GRAY,
        "lightgray" | "lightgrey" => css::LIGHT_GRAY,
        "darkgray" | "darkgrey" => css::DARK_GRAY,
        "cyan" | "aqua" => css::AQUA,
        "magenta" | "fuchsia" => css::FUCHSIA,
        "brown" => css::BROWN,
        "gold" => css::GOLD,
        "silver" => css::SILVER,
        "navy" => css::NAVY,
        "teal" => css::TEAL,
        "olive" => css::OLIVE,
        "maroon" => css::MAROON,
        "skyblue" => css::SKY_BLUE,
        "beige" => css::BEIGE,
        "tan" => css::TAN,
        _ => return None,
    };
    Some(c.into())
}

/// A `Color` in reflect JSON.
pub fn color_value(c: Color) -> Value {
    let s = c.to_srgba();
    json!({ "Srgba": { "red": s.red, "green": s.green, "blue": s.blue, "alpha": s.alpha } })
}

/// '#ff0000', 'red', [1, 0, 0] or {r, g, b} for a `Color` field → reflect JSON.
fn color_shorthand(patch: &Value) -> Option<Value> {
    let short = patch.is_string()
        || patch.is_array()
        || patch.as_object().is_some_and(|o| o.contains_key("r") && o.contains_key("g") && o.contains_key("b"));
    if !short {
        return None;
    }
    json_color(patch).ok().map(color_value)
}

fn option_inner(info: &TypeInfo) -> Option<Option<&'static TypeInfo>> {
    let TypeInfo::Enum(en) = info else { return None };
    if !info.type_path().starts_with("core::option::Option<") {
        return None;
    }
    Some(en.variant("Some").and_then(|v| match v {
        VariantInfo::Tuple(t) => t.field_at(0).and_then(|f| f.type_info()),
        _ => None,
    }))
}

/// Recursively merge `patch` into `base` without type information (objects
/// merge; everything else replaces).
pub fn merge_json(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(existing) => merge_json(existing, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// Convert friendly shorthands (colors) inside a full value.
pub fn normalize(patch: &Value, info: Option<&'static TypeInfo>) -> Value {
    let Some(info) = info else { return patch.clone() };
    if let Some(v) = shorthand(patch, info) {
        return v;
    }
    if let Some(inner) = option_inner(info) {
        return if patch.is_null() { Value::Null } else { normalize(patch, inner) };
    }
    match (info, patch) {
        (TypeInfo::Struct(s), Value::Object(p)) => Value::Object(
            p.iter().map(|(k, v)| (k.clone(), normalize(v, s.field(k).and_then(|f| f.type_info())))).collect(),
        ),
        (TypeInfo::TupleStruct(ts), _) if ts.field_len() == 1 => normalize(patch, ts.field_at(0).and_then(|f| f.type_info())),
        (TypeInfo::Enum(en), Value::Object(p)) if p.len() == 1 => {
            let (k, v) = p.iter().next().unwrap();
            let payload = match en.variant(k) {
                Some(VariantInfo::Struct(sv)) => match v {
                    Value::Object(fields) => Value::Object(
                        fields
                            .iter()
                            .map(|(fk, fv)| (fk.clone(), normalize(fv, sv.field(fk).and_then(|f| f.type_info()))))
                            .collect(),
                    ),
                    other => other.clone(),
                },
                Some(VariantInfo::Tuple(tv)) if tv.field_len() == 1 => normalize(v, tv.field_at(0).and_then(|f| f.type_info())),
                _ => v.clone(),
            };
            let mut m = Map::new();
            m.insert(k.clone(), payload);
            Value::Object(m)
        }
        _ => patch.clone(),
    }
}

fn merge_variant(base: &mut Value, patch: &Value, variant: Option<&VariantInfo>) {
    match variant {
        Some(VariantInfo::Struct(sv)) => match (&mut *base, patch) {
            (Value::Object(b), Value::Object(p)) => {
                for (k, v) in p {
                    let finfo = sv.field(k).and_then(|f| f.type_info());
                    match b.get_mut(k) {
                        Some(existing) => merge_typed(existing, v, finfo),
                        None => {
                            b.insert(k.clone(), normalize(v, finfo));
                        }
                    }
                }
            }
            (b, p) => *b = p.clone(),
        },
        Some(VariantInfo::Tuple(tv)) if tv.field_len() == 1 => {
            merge_typed(base, patch, tv.field_at(0).and_then(|f| f.type_info()))
        }
        _ => merge_json(base, patch),
    }
}

/// Deep-merge `patch` into `base` following the reflected type (see the
/// module docs). Without type information this is [`merge_json`].
pub fn merge_typed(base: &mut Value, patch: &Value, info: Option<&'static TypeInfo>) {
    let Some(info) = info else {
        merge_json(base, patch);
        return;
    };
    if base.is_null() {
        *base = normalize(patch, Some(info));
        return;
    }
    if let Some(v) = shorthand(patch, info) {
        *base = v;
        return;
    }
    if let Some(inner) = option_inner(info) {
        if patch.is_null() {
            *base = Value::Null;
        } else {
            merge_typed(base, patch, inner);
        }
        return;
    }
    match info {
        TypeInfo::Struct(s) => match (&mut *base, patch) {
            (Value::Object(b), Value::Object(p)) => {
                for (k, v) in p {
                    let finfo = s.field(k).and_then(|f| f.type_info());
                    match b.get_mut(k) {
                        Some(existing) => merge_typed(existing, v, finfo),
                        None => {
                            b.insert(k.clone(), normalize(v, finfo));
                        }
                    }
                }
            }
            (b, p) => *b = normalize(p, Some(info)),
        },
        TypeInfo::TupleStruct(ts) if ts.field_len() == 1 => {
            merge_typed(base, patch, ts.field_at(0).and_then(|f| f.type_info()))
        }
        TypeInfo::Enum(en) => {
            let base_variant = base.as_object().filter(|o| o.len() == 1).and_then(|o| o.keys().next().cloned());
            match (base_variant, patch.as_object()) {
                // Same variant: merge its payload.
                (Some(bv), Some(po)) if po.len() == 1 && po.contains_key(&bv) => {
                    let v = en.variant(&bv);
                    let b = base.get_mut(&bv).unwrap();
                    merge_variant(b, &po[&bv], v);
                }
                // Only fields of the current variant were given, e.g. {"radius": 2} for {"Sphere": {...}}.
                (Some(bv), Some(po)) if !po.keys().any(|k| en.variant(k).is_some()) => {
                    let v = en.variant(&bv);
                    let b = base.get_mut(&bv).unwrap();
                    merge_variant(b, patch, v);
                }
                _ => *base = normalize(patch, Some(info)),
            }
        }
        _ => *base = normalize(patch, Some(info)),
    }
}

/// Every enum field of a type with its variants in JSON form, for error
/// messages and docs: `shape: "Point" | {"Sphere": {"radius": f32}} | ...`.
/// (A default value only shows one variant, so the others' fields were
/// guesswork.) Colors and `Option`s are left out; they have shorthands.
pub fn enum_hints(info: &'static TypeInfo) -> Vec<String> {
    let mut out = Vec::new();
    collect_enums(info, "", 0, &mut out);
    out
}

/// `err` plus the type's [`enum_hints`] when the type has enum fields.
pub fn explain(err: impl std::fmt::Display, info: &'static TypeInfo) -> String {
    let hints = enum_hints(info);
    if hints.is_empty() { err.to_string() } else { format!("{err}. Enum fields take one of: {}", hints.join("; ")) }
}

fn collect_enums(info: &'static TypeInfo, path: &str, depth: u8, out: &mut Vec<String>) {
    if depth > 3 || info.type_path() == COLOR_PATH {
        return;
    }
    if let Some(inner) = option_inner(info) {
        if let Some(inner) = inner {
            collect_enums(inner, path, depth + 1, out);
        }
        return;
    }
    match info {
        TypeInfo::Struct(s) => {
            for f in s.iter() {
                let p = if path.is_empty() { f.name().to_string() } else { format!("{path}.{}", f.name()) };
                if let Some(fi) = f.type_info() {
                    collect_enums(fi, &p, depth + 1, out);
                }
            }
        }
        TypeInfo::TupleStruct(ts) if ts.field_len() == 1 => {
            if let Some(fi) = ts.field_at(0).and_then(|f| f.type_info()) {
                collect_enums(fi, path, depth + 1, out);
            }
        }
        TypeInfo::Enum(en) => {
            let name = if path.is_empty() { info.type_path_table().short_path().to_string() } else { path.to_string() };
            let variants: Vec<String> = en.iter().map(variant_form).collect();
            out.push(format!("{name}: {}", variants.join(" | ")));
        }
        _ => {}
    }
}

fn variant_form(v: &VariantInfo) -> String {
    match v {
        VariantInfo::Unit(u) => format!("\"{}\"", u.name()),
        VariantInfo::Tuple(t) => {
            let fields: Vec<&str> = t.iter().map(|f| f.type_path_table().short_path()).collect();
            match fields.as_slice() {
                [one] => format!("{{\"{}\": {one}}}", t.name()),
                many => format!("{{\"{}\": [{}]}}", t.name(), many.join(", ")),
            }
        }
        VariantInfo::Struct(s) => {
            let fields: Vec<String> = s.iter().map(|f| format!("\"{}\": {}", f.name(), f.type_path_table().short_path())).collect();
            format!("{{\"{}\": {{{}}}}}", s.name(), fields.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::reflect::Typed;

    #[derive(Reflect, Default)]
    struct Light {
        color: Color,
        power: f32,
        tint: Option<Color>,
    }

    fn base() -> Value {
        json!({ "color": { "Srgba": { "red": 1.0, "green": 1.0, "blue": 1.0, "alpha": 1.0 } }, "power": 1.0, "tint": null })
    }

    #[derive(Reflect, Default)]
    enum Shape {
        #[default]
        Point,
        Sphere {
            radius: f32,
        },
        Line(f32, f32),
    }

    #[derive(Reflect, Default)]
    struct Emitter {
        shape: Shape,
        color: Color,
        rate: f32,
    }

    #[test]
    fn errors_list_every_variant_with_its_fields() {
        assert_eq!(enum_hints(Emitter::type_info()), vec![r#"shape: "Point" | {"Sphere": {"radius": f32}} | {"Line": [f32, f32]}"#]);
        assert!(enum_hints(Light::type_info()).is_empty(), "colors and options have shorthands");
        assert!(explain("bad", Emitter::type_info()).starts_with("bad. Enum fields take one of: shape: "));
    }

    #[test]
    fn enums_switch_variant_instead_of_merging_two() {
        let mut v = base();
        let patch = json!({ "color": { "LinearRgba": { "red": 0.5, "green": 0.25, "blue": 0.0, "alpha": 1.0 } } });
        merge_typed(&mut v, &patch, Some(Light::type_info()));
        assert_eq!(v["color"], patch["color"]);
        assert_eq!(v["power"], json!(1.0));
        // Untyped, the same patch gives a value with two variants.
        let mut untyped = base();
        merge_json(&mut untyped, &patch);
        assert_eq!(untyped["color"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn same_variant_merges_and_shorthands_parse() {
        let mut v = base();
        merge_typed(&mut v, &json!({ "color": { "Srgba": { "green": 0.0 } }, "tint": "#ff0000" }), Some(Light::type_info()));
        assert_eq!(v["color"]["Srgba"]["green"], json!(0.0));
        assert_eq!(v["color"]["Srgba"]["red"], json!(1.0));
        assert_eq!(v["tint"]["Srgba"]["red"], json!(1.0));
        assert_eq!(v["tint"]["Srgba"]["blue"], json!(0.0));
        merge_typed(&mut v, &json!({ "tint": null }), Some(Light::type_info()));
        assert!(v["tint"].is_null());
    }

    #[derive(Reflect)]
    struct Plate {
        follow: String,
        owner: Entity,
        label: Option<String>,
    }

    #[test]
    fn entities_fill_entity_and_text_fields() {
        let e = Entity::from_raw_u32(42).unwrap();
        let mut v = json!({ "follow": "", "owner": 0, "label": null });
        let patch = json!({ "follow": { "entity": e.to_bits() }, "owner": { "entity": e.to_bits() }, "label": { "entity": e.to_bits() } });
        merge_typed(&mut v, &patch, Some(Plate::type_info()));
        assert_eq!(v["follow"], json!(e.to_bits().to_string()));
        assert_eq!(v["owner"], json!(e.to_bits()));
        assert_eq!(v["label"], json!(e.to_bits().to_string()), "inside an Option too");
        // A map with more keys is data, not an entity.
        let mut w = json!({ "follow": "" });
        merge_typed(&mut w, &json!({ "follow": { "entity": 1, "x": 2 } }), Some(Plate::type_info()));
        assert!(w["follow"].is_object());
    }

    #[test]
    fn camera_viewports_round_trip() {
        use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
        use serde::de::DeserializeSeed;
        let mut app = App::new();
        app.register_type::<bevy::camera::Viewport>();
        register_serde_gaps(&mut app);
        let registry = app.world().resource::<AppTypeRegistry>().read();
        let v = bevy::camera::Viewport { physical_position: UVec2::new(4, 8), physical_size: UVec2::new(640, 360), depth: 0.0..1.0 };
        let json = serde_json::to_value(TypedReflectSerializer::new(&v, &registry)).expect("serializes");
        assert_eq!(json["depth"], json!({ "start": 0.0, "end": 1.0 }));
        let reg = registry.get(std::any::TypeId::of::<bevy::camera::Viewport>()).unwrap();
        let back = TypedReflectDeserializer::new(reg, &registry).deserialize(&json).expect("deserializes");
        let back = <bevy::camera::Viewport as bevy::reflect::FromReflect>::from_reflect(back.as_ref()).unwrap();
        assert_eq!(back.depth, 0.0..1.0);
        assert_eq!(back.physical_size, UVec2::new(640, 360));
    }

    #[test]
    fn floats_json_cant_hold_round_trip_as_words() {
        use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
        use serde::de::DeserializeSeed;
        #[derive(Reflect, Debug, PartialEq)]
        struct Lens {
            max_depth: f32,
            near: f64,
            focus: f32,
            whole: f32,
        }
        let mut registry = TypeRegistry::default();
        registry.register::<Lens>();
        let lens = Lens { max_depth: f32::INFINITY, near: f64::NEG_INFINITY, focus: 2.5, whole: 3.0 };
        let processor = JsonSerializeProcessor { handles: None };
        let json = serde_json::to_value(TypedReflectSerializer::with_processor(&lens, &registry, &processor)).unwrap();
        assert_eq!(json, json!({ "max_depth": "inf", "near": "-inf", "focus": 2.5, "whole": 3.0 }));
        // Back, also from the other spellings and a whole number.
        let reg = registry.get(TypeId::of::<Lens>()).unwrap();
        let read = |v: &Value| {
            let mut p = JsonDeserializeProcessor { handles: None };
            let b = TypedReflectDeserializer::with_processor(reg, &registry, &mut p).deserialize(v).map_err(|e| e.to_string())?;
            Ok::<_, String>(<Lens as FromReflect>::from_reflect(b.as_ref()).unwrap())
        };
        assert_eq!(read(&json).unwrap(), lens);
        let other = read(&json!({ "max_depth": "Infinity", "near": 1, "focus": "NaN", "whole": 3 })).unwrap();
        assert!(other.max_depth.is_infinite() && other.focus.is_nan() && other.near == 1.0);
        let err = read(&json!({ "max_depth": "far", "near": 0, "focus": 0, "whole": 0 })).unwrap_err();
        assert!(err.contains("\"inf\""), "{err}");
    }

    #[test]
    fn entity_refs_parse_both_forms() {
        let e = Entity::from_raw_u32(7).unwrap();
        assert_eq!(parse_entity_ref(&e.to_bits().to_string()), Some(e));
        assert_eq!(parse_entity_ref(&format!(" {e} ")), Some(e), "the Hierarchy's {e}");
        for not_one in ["", "Hero", "v2", "7v", "Level1v2", "-3"] {
            assert_eq!(parse_entity_ref(not_one), None, "{not_one:?}");
        }
    }
}
