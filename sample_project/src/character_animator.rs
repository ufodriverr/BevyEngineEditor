//! Feeds a character's Animator from its CharacterController3d (Unity's usual
//! `animator.SetFloat("Speed", ...)` script; `scripts/character_animator.rhai`
//! in Rust).
//!
//! Put it on the object with the CharacterController3d (its built-in Move /
//! Jump input moves it). The Animator, with a controller such as
//! animators/character.animator.ron, goes on the same object, or on a child
//! that holds the model: then name that child in `animator_object`.
//!
//! The parameters it sets (the controller from Assets > Create > Animator
//! Controller has them):
//!   Speed    (Float)   how fast it moves along the ground, units per second
//!   Grounded (Bool)    standing on something
//!   Jump     (Trigger) the Jump action was pressed while standing

use engine::prelude::*;
use engine::runtime::animator::{AnimatorCommand, AnimatorRequest, AnimatorValue};

/// Sets the Animator's Speed, Grounded and Jump from the character controller.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct CharacterAnimator {
    /// The object below this one that has the Animator (e.g. "Fox"). Empty: this object.
    #[reflect(@AssetField::Object)]
    pub animator_object: String,
}

/// Every frame, like Unity's SetFloat / SetBool in Update: Speed and Grounded
/// are the controller's state after its last move.
#[system(Update)]
fn feed_animator(
    actions: Res<InputActions>,
    characters: Query<(Entity, &CharacterAnimator, &CharacterState)>,
    children: Query<&Children>,
    names: Query<&Name>,
    mut animators: MessageWriter<AnimatorRequest>,
) {
    for (me, character, state) in &characters {
        let Some(animator) = animator_of(me, &character.animator_object, &children, &names) else { continue };
        let v = state.velocity;
        animators.write(set(animator, "Speed", AnimatorValue::Float(Vec3::new(v.x, 0.0, v.z).length())));
        animators.write(set(animator, "Grounded", AnimatorValue::Bool(state.grounded)));
        if state.grounded && actions.just_pressed("Jump") {
            animators.write(set(animator, "Jump", AnimatorValue::Trigger(true)));
        }
    }
}

/// The object with the Animator: `me`, or the nearest object below it with
/// that name (the Rhai `this.child(name)`).
fn animator_of(me: Entity, object: &str, children: &Query<&Children>, names: &Query<&Name>) -> Option<Entity> {
    if object.is_empty() {
        return Some(me);
    }
    children.iter_descendants(me).find(|e| names.get(*e).is_ok_and(|n| n.as_str() == object))
}

/// A request to set one of the Animator's parameters (the Rhai
/// `anim_set_float` / `anim_set_bool` / `anim_trigger`).
fn set(animator: Entity, parameter: &str, value: AnimatorValue) -> AnimatorRequest {
    AnimatorRequest { entity: animator, command: AnimatorCommand::Set { parameter: parameter.to_string(), value } }
}
