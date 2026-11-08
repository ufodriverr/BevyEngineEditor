// Feeds a character's Animator from its CharacterController3d (Unity's
// usual animator.SetFloat("Speed", ...) script).
//
// Put it on the object with the CharacterController3d (its built-in Move /
// Jump input moves it). The Animator, with a controller such as
// animators/character.animator.ron, goes on the same object (next to the
// GltfModel), or on a child that holds the model: then type that child's
// name in the Inspector (Script > params > animator_object).
//
// The parameters it sets (the controller from Assets > Create > Animator
// Controller has them):
//   Speed    (Float)   how fast it moves along the ground, units per second
//   Grounded (Bool)    standing on something
//   Jump     (Trigger) the Jump action was pressed while standing

fn update(dt) {
    let name = param("animator_object", "");
    let anim = if name == "" { this } else { this.child(name) };
    if anim == () {
        return;
    }
    let v = this.velocity;
    anim.anim_set_float("Speed", vec3(v.x, 0.0, v.z).length());
    anim.anim_set_bool("Grounded", this.grounded);
    if this.grounded && action_just_pressed("Jump") {
        anim.anim_trigger("Jump");
    }
}
