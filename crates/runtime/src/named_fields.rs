//! Named fields: a component can give the Inspector friendly names for some of
//! its fields, per entity. A shader says its `params.x` is "speed", and the
//! Inspector shows a "speed" row at the top of the ShaderMaterial card (like
//! the properties of a Unity material).
//!
//! Implement [`NamedFields`] and add `#[reflect(NamedFields)]`; the editor finds
//! it through the type registry, so it needs no knowledge of the component.

use bevy::prelude::*;

/// One friendly row: a label for one or more reflected fields (paths such as
/// `params.x`, or `extra_params.x` + `extra_params.y` for a 2D value).
#[derive(Clone, Debug, PartialEq)]
pub struct NamedField {
    pub label: String,
    pub paths: Vec<String>,
    /// Longer description (tooltip).
    pub hint: String,
}

pub trait NamedFields {
    fn named_fields(world: &World, entity: Entity) -> Vec<NamedField>;
}

/// Type data for [`NamedFields`] components.
#[derive(Clone)]
pub struct ReflectNamedFields {
    pub get: fn(&World, Entity) -> Vec<NamedField>,
}

impl<T: NamedFields> bevy::reflect::FromType<T> for ReflectNamedFields {
    fn from_type() -> Self {
        Self { get: T::named_fields }
    }
}
