//! Scene-view handles that edit a component's shape (Unity's Edit Collider).
//! The crate that owns the component says how to read and write its shape
//! as an [`EditShape`] ([`ShapeEditors`]); the editor draws a dot on each
//! face, radius and end and writes back what a drag changes. (The editor
//! crate doesn't depend on that crate.)

use std::any::TypeId;

use bevy::prelude::*;

/// A shape the handles edit, in the object's local space (before its
/// Transform's scale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditShape {
    Box { center: Vec3, size: Vec3 },
    Sphere { center: Vec3, radius: f32 },
    /// Along local Y; `length` is the straight middle part (Bevy's `Capsule3d`).
    Capsule { center: Vec3, radius: f32, length: f32 },
    /// Along local Y.
    Cylinder { center: Vec3, radius: f32, height: f32 },
}

impl EditShape {
    pub fn center(&self) -> Vec3 {
        match *self {
            EditShape::Box { center, .. }
            | EditShape::Sphere { center, .. }
            | EditShape::Capsule { center, .. }
            | EditShape::Cylinder { center, .. } => center,
        }
    }
}

/// How one component's shape is read and written.
#[derive(Clone, Copy)]
pub struct ShapeEditor {
    /// The Inspector button's text ("Edit Collider").
    pub label: &'static str,
    /// The shape now (None: it has no handles, e.g. a mesh collider).
    pub read: fn(&World, Entity) -> Option<EditShape>,
    /// Make the component's shape `shape`.
    pub write: fn(&mut World, Entity, EditShape),
}

/// The components whose shape the Scene view can edit, by type.
#[derive(Resource, Default, Clone)]
pub struct ShapeEditors(pub Vec<(TypeId, ShapeEditor)>);

impl ShapeEditors {
    pub fn get(&self, component: TypeId) -> Option<ShapeEditor> {
        self.0.iter().find(|(t, _)| *t == component).map(|(_, e)| *e)
    }
}

pub trait ShapeEditorAppExt {
    /// Give `C`'s Inspector card an Edit button and the Scene view handles.
    fn add_shape_editor<C: Component>(&mut self, editor: ShapeEditor) -> &mut Self;
}

impl ShapeEditorAppExt for App {
    fn add_shape_editor<C: Component>(&mut self, editor: ShapeEditor) -> &mut Self {
        self.init_resource::<ShapeEditors>();
        self.world_mut().resource_mut::<ShapeEditors>().0.push((TypeId::of::<C>(), editor));
        self
    }
}
