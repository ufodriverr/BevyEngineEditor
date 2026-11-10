//! Feeds a character's Animator from its CharacterController3d (Unity's
//! usual animator.SetFloat("Speed", ...) script).
//!
//! Put it on the object with the CharacterController3d (its built-in Move /
//! Jump input moves it). The Animator, with a controller such as
//! animators/character.animator.ron, goes on the same object (next to the
//! GltfModel), or on a child that holds the model: then pick that child in
//! the Inspector's Animator field.
//!
//! The parameters it sets (the controller from Assets > Create > Animator
//! Controller has them):
//!   Speed    (Float)   how fast it moves along the ground, units per second
//!   Grounded (Bool)    standing on something
//!   Jump     (Trigger) the Jump action was pressed while standing

use engine::prelude::*;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct CharacterAnimator {
    /// The object with the Animator (e.g. the model child "Fox"). Empty: this object.
    #[entities]
    pub animator: Option<Entity>,
}

/// `before`: the Animators see this frame's values this frame.
#[system(Update, before = AnimatorSystems::Apply)]
fn feed_animator(actions: Res<InputActions>, mut animators: Animators, characters: Query<(Entity, &CharacterAnimator, &CharacterState)>) {
    for (me, character, state) in &characters {
        let animator = character.animator.unwrap_or(me);
        let v = state.velocity;
        animators.set_float(animator, "Speed", Vec3::new(v.x, 0.0, v.z).length());
        animators.set_bool(animator, "Grounded", state.grounded);
        if state.grounded && actions.just_pressed("Jump") {
            animators.trigger(animator, "Jump");
        }
    }
}
