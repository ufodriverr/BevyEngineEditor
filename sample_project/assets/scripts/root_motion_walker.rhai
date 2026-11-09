// The root-motion demo's walker: walks for a while, turns left, walks
// again, so the dummy goes round a square. The script only sets the
// Animator's parameters; the Animator (Root Motion: Apply) moves the object
// as far as the Walk clip's root bone goes (1.4 m/s) and turns it as far as
// TurnLeft turns it (90 degrees).
//
// Put it on the object with the Animator (animators/root_motion_dummy.animator.ron).
//   walk_seconds   how long each side is walked (default 3)

fn start() {
    this.turning = false;
    this.left = param("walk_seconds", 3.0);
}

fn update(dt) {
    this.left -= dt;
    if this.turning {
        // Back to walking once the turn has played (the Animator went to Idle).
        if this.left <= 0.0 && this.anim_state() == "Idle" {
            this.turning = false;
            this.left = param("walk_seconds", 3.0);
        }
    } else {
        this.anim_set_float("Speed", 1.4);
        if this.left <= 0.0 {
            this.anim_set_float("Speed", 0.0);
            this.anim_trigger("TurnLeft");
            this.turning = true;
            this.left = 0.5;
        }
    }
}
