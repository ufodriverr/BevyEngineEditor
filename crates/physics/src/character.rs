//! A kinematic capsule character controller (Unity's `CharacterController`),
//! built on avian's move-and-slide.
//!
//! Each frame the controller works out the velocity of its move (the input
//! times `speed`, or an explicit `CharacterState::motion`, plus gravity scaled
//! by `gravity_scale`, a jump and a decaying push), slides the capsule along
//! what it hits, climbs ledges up to `step_offset` and keeps to the ground
//! going down them, then reports what the move touched: `collision_flags`, the
//! `hits` list, and the messages [`CharacterLanded`], [`CharacterLeftGround`]
//! and [`ControllerColliderHit`] (sent by the move that saw it happen).

use std::time::Duration;

use avian3d::prelude::*;
use bevy::prelude::*;
use editor_runtime::EditorOnly;

/// Kinematic capsule that walks, slides along walls, climbs gentle slopes and
/// low steps, falls and jumps. It brings its own capsule collider (don't add a
/// `Collider3d` or `RigidBody3d` to the same entity). The capsule's bottom is
/// at the entity's origin.
///
/// Input: with `keyboard` on, WASD / arrows move and Space jumps. They move
/// along the world axes, or where the object named in `relative_to` (the
/// camera) looks, like Unity's Starter Assets. Scripts can drive it instead
/// with `this.move(dir)` (a world direction) / `this.jump()`, or move it at a
/// velocity with `this.move_velocity(v)`.
///
/// A model (an imported glTF) goes on a child: the controller moves and turns
/// this object, and the child follows.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct CharacterController3d {
    pub radius: f32,
    /// Total height of the capsule (>= 2 × radius).
    pub height: f32,
    /// Walk speed (units/second): what the Move input or `this.move(dir)`
    /// walks at. A velocity given with `this.move_velocity(v)` (or
    /// `CharacterState::motion` from Rust) replaces it for that frame.
    pub speed: f32,
    /// Upward speed when jumping.
    pub jump_speed: f32,
    /// Gravity acceleration (positive = down). `CharacterState::gravity_scale`
    /// scales it (0 = hang in the air).
    pub gravity: f32,
    /// Steepest slope that counts as ground (Unity's Slope Limit): it can't
    /// walk up anything steeper, and slides down it.
    pub max_slope_degrees: f32,
    /// Ledges up to this height are climbed without jumping, and going down
    /// them it keeps to the ground instead of falling (Unity's Step Offset).
    /// 0: off.
    pub step_offset: f32,
    /// The gap kept between the capsule and what it touches (Unity's Skin
    /// Width). Raise it a little when the character snags in tight corners.
    pub skin_width: f32,
    /// How fast a push (`this.apply_impulse(v)`, a knock-back) slows down,
    /// in units/second².
    pub push_deceleration: f32,
    /// Built-in player input: the project's Move and Jump input actions
    /// (WASD / arrows / left stick, Space / the gamepad's South button;
    /// Project Settings ▸ Input).
    pub keyboard: bool,
    /// Turn to face the movement direction.
    pub face_movement: bool,
    /// How it turns toward where it walks (with `face_movement`).
    pub turning: Turning,
    /// The built-in input moves relative to this object's facing (by its
    /// `Name`; usually the camera): W walks where it looks, flattened onto the
    /// ground. Empty: along the world axes (W = -Z, D = +X).
    #[reflect(@editor_runtime::AssetField::Object)]
    pub relative_to: String,
    /// Its collision layer (Project Settings ▸ Physics ▸ Layers).
    #[reflect(@editor_runtime::AssetField::Layer)]
    pub layer: String,
}

impl Default for CharacterController3d {
    fn default() -> Self {
        Self {
            radius: 0.4,
            height: 1.8,
            speed: 5.0,
            jump_speed: 6.0,
            gravity: 20.0,
            max_slope_degrees: 50.0,
            // Unity's default Step Offset.
            step_offset: 0.3,
            // avian's own move-and-slide default (what the controller used before it was a setting).
            skin_width: 0.01,
            push_deceleration: 20.0,
            keyboard: true,
            face_movement: true,
            turning: Turning::Instant,
            relative_to: String::new(),
            layer: "Default".into(),
        }
    }
}

/// Where a character's last move touched something (Unity's
/// `CharacterController.collisionFlags`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CollisionFlags {
    /// Ground it stands on: a slope up to `max_slope_degrees`, or the top of
    /// a ledge it is perched on. The same as `CharacterState::grounded`.
    pub below: bool,
    /// Walls, and slopes too steep to stand on.
    pub sides: bool,
    /// A ceiling (a surface facing down at least as steeply as walkable
    /// ground faces up).
    pub above: bool,
}

impl CollisionFlags {
    fn add(&mut self, side: HitSide) {
        match side {
            HitSide::Below => self.below = true,
            HitSide::Sides => self.sides = true,
            HitSide::Above => self.above = true,
        }
    }

    /// Nothing touched.
    pub fn none(&self) -> bool {
        !self.below && !self.sides && !self.above
    }
}

/// Which part of the capsule a contact is on, for [`CollisionFlags`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitSide {
    Below,
    Sides,
    Above,
}

/// Something the character's move pushed into this frame (Unity's
/// `ControllerColliderHit`): it ends the move touching it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerHit {
    /// The collider's entity.
    pub other: Entity,
    /// The contact point (world space).
    pub point: Vec3,
    /// The surface's normal at the contact, pointing out of `other` toward
    /// the character (world space, unit length).
    pub normal: Vec3,
}

/// Runtime state of a [`CharacterController3d`] (not saved). Game code and
/// scripts ask for this frame's move here (`move_input`, `motion`, `jump`,
/// `gravity_scale`, `add_impulse`) and read what the move did (`grounded`,
/// `velocity`, `collision_flags`, `hits`).
#[derive(Component, Clone, Debug)]
pub struct CharacterState {
    /// The velocity of the last move after collisions. Its `y` carries over
    /// to the next frame (falling, a jump of the game's own); `x` / `z` are
    /// worked out again each frame from the input or `motion`.
    pub velocity: Vec3,
    /// Standing on ground after the last move (`collision_flags.below`).
    pub grounded: bool,
    /// Desired horizontal direction for this frame (length ≤ 1), walked at
    /// the controller's `speed`. Reset after use.
    pub move_input: Vec3,
    /// A horizontal world velocity for this frame (Unity's
    /// `CharacterController.SimpleMove`): replaces `move_input × speed` and
    /// the built-in input; its `y` is not used (vertical speed is `velocity.y`,
    /// with gravity and `jump`). Reset after use.
    pub motion: Option<Vec3>,
    /// Jump on this frame if grounded. Reset after use.
    pub jump: bool,
    /// Gravity multiplier, kept until changed: 1 = the controller's
    /// `gravity`, 0 = no gravity (hang: a wall cling, a hover).
    pub gravity_scale: f32,
    /// A horizontal push (knock-back) added to every move; it slows down at
    /// the controller's `push_deceleration` and stops against walls. Add to it
    /// with [`CharacterState::add_impulse`].
    pub push: Vec3,
    /// Where the last move touched something.
    pub collision_flags: CollisionFlags,
    /// What the last move pushed into (also sent as [`ControllerColliderHit`]).
    pub hits: Vec<ControllerHit>,
    shape: Option<(f32, f32)>,
    /// The plain capsule used for move-and-slide (shape casts don't support compound shapes).
    cast_shape: Option<Collider>,
}

impl Default for CharacterState {
    fn default() -> Self {
        Self {
            velocity: Vec3::ZERO,
            grounded: false,
            move_input: Vec3::ZERO,
            motion: None,
            jump: false,
            gravity_scale: 1.0,
            push: Vec3::ZERO,
            collision_flags: CollisionFlags::default(),
            hits: Vec::new(),
            shape: None,
            cast_shape: None,
        }
    }
}

impl CharacterState {
    /// A sudden change of velocity (a knock-back, an explosion's push): the
    /// horizontal part goes into `push` (it slides the character and slows
    /// down), the vertical part into `velocity.y` (a launch that gravity
    /// brings down).
    pub fn add_impulse(&mut self, velocity_change: Vec3) {
        self.push += Vec3::new(velocity_change.x, 0.0, velocity_change.z);
        self.velocity.y += velocity_change.y;
    }
}

/// A character's move ended on the ground after being in the air (sent by the
/// move that touched down, also on the first frame a character stands).
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct CharacterLanded {
    pub entity: Entity,
    /// How fast it was falling as it landed (units/second, ≥ 0).
    pub fall_speed: f32,
}

/// A character's move left the ground.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct CharacterLeftGround {
    pub entity: Entity,
    /// It went up (a jump, or vertical speed the game gave it); false when it
    /// walked off a ledge or the ground fell away.
    pub jumped: bool,
}

/// A character's move pushed into a collider (Unity's
/// `OnControllerColliderHit`): one per [`ControllerHit`], every frame it
/// pushes into it (the ground too while gravity presses it down).
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct ControllerColliderHit {
    /// The character.
    pub entity: Entity,
    /// The collider it hit.
    pub other: Entity,
    pub point: Vec3,
    /// Out of `other`, toward the character.
    pub normal: Vec3,
    /// The direction the character was moving (unit length; zero if it wasn't).
    pub move_direction: Vec3,
}

/// The entity's own collider: a capsule whose bottom is at the entity origin.
fn body_collider(radius: f32, length: f32) -> Collider {
    Collider::compound(vec![(Vec3::Y * (length * 0.5 + radius), Quat::IDENTITY, Collider::capsule(radius, length))])
}

/// The ledge test looks this share of the capsule's radius past an edge for
/// the flat top it stands on (see `Mover::ledge_top`).
const LEDGE_PROBE_RADIUS_SHARE: f32 = 0.1;

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn run_character_controllers(
    mut commands: Commands,
    time: Res<Time>,
    actions: Res<editor_runtime::input_actions::InputActions>,
    mut q: Query<
        (
            Entity,
            &CharacterController3d,
            &mut Transform,
            Option<&mut CharacterState>,
            Option<&ChildOf>,
            Option<&CollisionLayers>,
        ),
        Without<EditorOnly>,
    >,
    parents: Query<&GlobalTransform>,
    named: Query<(&Name, &GlobalTransform)>,
    move_and_slide: MoveAndSlide,
    mut landed: MessageWriter<CharacterLanded>,
    mut left_ground: MessageWriter<CharacterLeftGround>,
    mut collider_hits: MessageWriter<ControllerColliderHit>,
    hitboxes: Query<Entity, With<crate::hitbox::HitboxBody>>,
) {
    let dt = time.delta_secs();
    // Hitboxes (its own and other characters') never block a controller.
    let hitboxes: Vec<Entity> = hitboxes.iter().collect();
    for (e, cc, mut transform, state, child_of, layers) in &mut q {
        let radius = cc.radius.max(0.01);
        let length = (cc.height - 2.0 * radius).max(0.0);
        let Some(mut state) = state else {
            commands.entity(e).insert((
                CharacterState {
                    shape: Some((radius, length)),
                    cast_shape: Some(Collider::capsule(radius, length)),
                    ..default()
                },
                RigidBody::Kinematic,
                body_collider(radius, length),
            ));
            continue;
        };
        if state.shape != Some((radius, length)) {
            state.shape = Some((radius, length));
            state.cast_shape = Some(Collider::capsule(radius, length));
            commands.entity(e).insert(body_collider(radius, length));
            continue;
        }
        let Some(cast_shape) = state.cast_shape.clone() else { continue };
        if dt <= 0.0 {
            continue;
        }

        // This frame's requests.
        let motion = state.motion.take();
        let mut input = state.move_input;
        if cc.keyboard && motion.is_none() {
            // The Move action's y is forward: -Z, turned to where `relative_to` looks.
            let heading = if cc.relative_to.is_empty() {
                0.0
            } else if let Some((_, reference)) = named.iter().find(|(n, _)| n.as_str() == cc.relative_to) {
                heading_yaw(reference.rotation())
            } else {
                warn_once!(
                    "CharacterController3d on {e}: no object named '{}' to move relative to; moving along the world axes",
                    cc.relative_to
                );
                0.0
            };
            input += relative_move(actions.vector("Move"), heading);
        }
        input.y = 0.0;
        let input = input.clamp_length_max(1.0);
        let jump = state.jump || (cc.keyboard && actions.just_pressed("Jump"));
        state.move_input = Vec3::ZERO;
        state.jump = false;

        // The move's velocity: walking (or the explicit motion), the vertical
        // speed it carries, a jump, gravity, and the push on top.
        let walk = match motion {
            Some(m) => Vec3::new(m.x, 0.0, m.z),
            None => Vec3::new(input.x * cc.speed, 0.0, input.z * cc.speed),
        };
        let mut velocity = Vec3::new(walk.x, state.velocity.y, walk.z);
        let grounded_before = state.grounded;
        if grounded_before && jump {
            velocity.y = cc.jump_speed;
        }
        velocity.y -= cc.gravity * state.gravity_scale * dt;
        let push = Vec3::new(state.push.x, 0.0, state.push.z);
        velocity += push;
        // Going up this move (a jump or a launch): no step-up, no keeping to the ground.
        let rising = velocity.y > 0.0;

        // Only what its layer collides with (the Layer Collision Matrix);
        // the layers are set by `sync_collision_layers`. Not itself, no hitbox.
        let filter = SpatialQueryFilter::from_mask(layers.map_or(LayerMask::ALL, |l| l.filters))
            .with_excluded_entities(std::iter::once(e).chain(hitboxes.iter().copied()));
        // The cast runs in world space; a controller under a moved or turned
        // parent (a prefab instance) converts through the parent's transform.
        let parent = child_of.and_then(|c| parents.get(c.parent()).ok()).map(|g| g.compute_transform()).unwrap_or_default();
        let world_rotation = parent.rotation * transform.rotation;
        let world_position = parent.transform_point(transform.translation);
        let center_offset = world_rotation * Vec3::Y * (length * 0.5 + radius);
        let config = MoveAndSlideConfig { skin_width: cc.skin_width.max(0.0), ..default() };
        let mover = Mover {
            mas: &move_and_slide,
            shape: &cast_shape,
            rotation: world_rotation,
            config: &config,
            filter: &filter,
            center_offset,
            min_ground_dot: cc.max_slope_degrees.clamp(0.0, 90.0).to_radians().cos(),
            step_offset: cc.step_offset.max(0.0),
            skin: move_and_slide.length_unit.0 * cc.skin_width.max(0.0),
            probe: radius * LEDGE_PROBE_RADIUS_SHARE,
            dt,
        };

        // The move, and the step-up when a ledge stopped it.
        let start = world_position + center_offset;
        let (mut center, mut moved_velocity) = mover.slide(start, velocity);
        let flat = Vec3::new(velocity.x, 0.0, velocity.z);
        let along = flat.normalize_or_zero();
        let wanted = flat.length() * dt;
        let progress = (center - start).dot(along);
        // Ground the contacts may not show: a step's landing, or the ground it kept to.
        let mut ground_found = false;
        if should_try_step(mover.step_offset, grounded_before, rising, wanted, progress, mover.skin)
            && let Some((stepped, stepped_velocity)) = mover.step_up(start, flat)
            && step_wins(progress, (stepped - start).dot(along), mover.skin)
        {
            center = stepped;
            moved_velocity = stepped_velocity;
            ground_found = true;
        }

        // What it touches now, and keeping to the ground going down a step or slope.
        let mut hits = std::mem::take(&mut state.hits);
        mover.contacts(center, velocity, &mut hits);
        let mut flags = mover.flags(&hits);
        if should_snap(mover.step_offset, grounded_before, rising, flags.below || ground_found)
            && let Some((down, point, normal)) = mover.cast(center, Vec3::NEG_Y * mover.step_offset)
            && mover.supports(point, normal)
        {
            center -= Vec3::Y * down;
            ground_found = true;
            mover.contacts(center, velocity, &mut hits);
            flags = mover.flags(&hits);
        }
        flags.below |= ground_found;
        let grounded = flags.below;

        let world_position = center - center_offset;
        let to_local = parent.compute_affine().inverse();
        transform.translation = to_local.transform_point3(world_position);
        state.velocity = moved_velocity;
        if grounded && state.velocity.y < 0.0 {
            state.velocity.y = 0.0;
        }
        state.grounded = grounded;
        state.collision_flags = flags;
        // The push stops against what it hit and slows down.
        let blocked = hits.iter().fold(push, |p, h| block_push(p, h.normal));
        state.push = decay_push(blocked, cc.push_deceleration, dt);

        // Tell the game what this move did.
        match ground_change(grounded_before, grounded, velocity.y) {
            Some(GroundChange::Landed { fall_speed }) => {
                landed.write(CharacterLanded { entity: e, fall_speed });
            }
            Some(GroundChange::LeftGround { jumped }) => {
                left_ground.write(CharacterLeftGround { entity: e, jumped });
            }
            None => {}
        }
        let move_direction = velocity.normalize_or_zero();
        for h in &hits {
            collider_hits.write(ControllerColliderHit { entity: e, other: h.other, point: h.point, normal: h.normal, move_direction });
        }
        state.hits = hits;

        let facing = match motion {
            Some(m) => Vec3::new(m.x, 0.0, m.z),
            None => Vec3::new(input.x, 0.0, input.z),
        };
        if cc.face_movement && facing.length_squared() > 1e-4 {
            let target = direction_yaw(facing);
            let yaw = match cc.turning {
                Turning::Instant => target,
                Turning::Smooth { degrees_per_second } => {
                    turn_toward(heading_yaw(world_rotation), target, degrees_per_second.max(0.0).to_radians() * dt)
                }
            };
            transform.rotation = (parent.rotation.inverse() * Quat::from_rotation_y(yaw)).normalize();
        }
    }
}

/// One controller's move this frame: its capsule and what it collides with.
struct Mover<'a, 'w, 's> {
    mas: &'a MoveAndSlide<'w, 's>,
    shape: &'a Collider,
    rotation: Quat,
    config: &'a MoveAndSlideConfig,
    filter: &'a SpatialQueryFilter,
    /// From the capsule's bottom (the entity's origin) to its centre, world space.
    center_offset: Vec3,
    /// Cosine of the slope limit: a normal at least this upright is ground.
    min_ground_dot: f32,
    step_offset: f32,
    /// The skin width in world units.
    skin: f32,
    /// How far past an edge the ledge test looks (world units).
    probe: f32,
    dt: f32,
}

impl Mover<'_, '_, '_> {
    /// Move-and-slide from `center` at `velocity` for this frame. A slope too
    /// steep to stand on (or a ledge higher than the step offset) only stops
    /// the horizontal motion: the slide doesn't carry the capsule up it.
    fn slide(&self, center: Vec3, velocity: Vec3) -> (Vec3, Vec3) {
        let out = self.mas.move_and_slide(
            self.shape,
            center,
            self.rotation,
            velocity,
            Duration::from_secs_f32(self.dt),
            self.config,
            self.filter,
            |hit| {
                let normal = **hit.normal;
                if is_steep(normal.y, self.min_ground_dot) {
                    let bottom = *hit.position - self.center_offset;
                    let climbable = hit.point.y - bottom.y <= self.step_offset && self.ledge_top(hit.point, normal);
                    if !climbable {
                        *hit.velocity = without_climb(*hit.velocity, normal);
                    }
                }
                MoveAndSlideHitResponse::Accept
            },
        );
        (out.position, out.projected_velocity)
    }

    /// Sweep the capsule from `center` by `movement`: the safe distance it can
    /// go (keeping the skin width), the point it hits and that surface's normal.
    fn cast(&self, center: Vec3, movement: Vec3) -> Option<(f32, Vec3, Vec3)> {
        self.mas
            .cast_move(self.shape, center, self.rotation, movement, self.skin, self.filter)
            .map(|h| (h.distance, h.point1, h.normal1))
    }

    /// Unity's step: up by the step offset (less under a ceiling), the
    /// horizontal move, then down onto what is there. The new centre and
    /// velocity, when it came down on something it can stand on.
    fn step_up(&self, start: Vec3, flat_velocity: Vec3) -> Option<(Vec3, Vec3)> {
        let lift = self.cast(start, Vec3::Y * self.step_offset).map_or(self.step_offset, |(d, _, _)| d);
        if lift <= self.skin {
            return None;
        }
        let (moved, v) = self.slide(start + Vec3::Y * lift, flat_velocity);
        let (down, point, normal) = self.cast(moved, Vec3::NEG_Y * lift)?;
        self.supports(point, normal).then(|| (moved - Vec3::Y * down, Vec3::new(v.x, 0.0, v.z)))
    }

    /// Can it stand on this contact: walkable ground, or the top of a ledge
    /// whose edge it touches.
    fn supports(&self, point: Vec3, normal: Vec3) -> bool {
        normal.y >= self.min_ground_dot || (is_steep(normal.y, self.min_ground_dot) && self.ledge_top(point, normal))
    }

    /// A contact on an edge reports a slanted normal (from the edge to the
    /// capsule) even when the edge is the corner of a flat top. Is it? A
    /// short ray down just past the edge (away from the capsule) finds that
    /// top's own normal; on a real steep slope the ray starts inside the slope
    /// or hits the slope itself.
    fn ledge_top(&self, point: Vec3, normal: Vec3) -> bool {
        let away = -Vec3::new(normal.x, 0.0, normal.z).normalize_or_zero();
        let origin = point + away * self.probe + Vec3::Y * self.probe;
        self.mas
            .spatial_query
            .cast_ray_predicate(origin, Dir3::NEG_Y, self.probe * 2.0, true, self.filter, &|other| {
                // Sensors aren't ground (move-and-slide skips them too).
                self.mas.colliders.contains(other)
            })
            .is_some_and(|h| h.distance > 0.0 && h.normal.y >= self.min_ground_dot)
    }

    /// What the capsule at `center` touches that the move at `velocity` pushed
    /// into (written into `out`).
    fn contacts(&self, center: Vec3, velocity: Vec3, out: &mut Vec<ControllerHit>) {
        out.clear();
        self.mas.intersections(self.shape, center, self.rotation, self.skin * 2.0, self.filter, |other, contact, normal| {
            let normal = *normal;
            if pushed_into(velocity, normal) {
                out.push(ControllerHit { other, point: contact.point, normal });
            }
            true
        });
    }

    fn flags(&self, hits: &[ControllerHit]) -> CollisionFlags {
        let mut flags = CollisionFlags::default();
        for h in hits {
            let ledge = is_steep(h.normal.y, self.min_ground_dot) && self.ledge_top(h.point, h.normal);
            flags.add(classify_contact(h.normal.y, self.min_ground_dot, ledge));
        }
        flags
    }
}

/// Was this contact hit by the move (the velocity goes into the surface)?
pub fn pushed_into(velocity: Vec3, normal: Vec3) -> bool {
    velocity.dot(normal) < 0.0
}

/// A surface facing up, but too steep to stand on (`min_ground_dot`: the
/// cosine of the slope limit).
pub fn is_steep(normal_y: f32, min_ground_dot: f32) -> bool {
    normal_y > 0.0 && normal_y < min_ground_dot
}

/// Which part of the capsule a contact with this normal is on: ground up to
/// the slope limit is below, a ceiling at least as steep is above, the rest
/// (walls, steep slopes) is the sides, except a ledge's edge it is perched on
/// (`ledge_top`), which is ground.
pub fn classify_contact(normal_y: f32, min_ground_dot: f32, ledge_top: bool) -> HitSide {
    if normal_y >= min_ground_dot || (is_steep(normal_y, min_ground_dot) && ledge_top) {
        HitSide::Below
    } else if normal_y <= -min_ground_dot {
        HitSide::Above
    } else {
        HitSide::Sides
    }
}

/// `velocity` without its horizontal part going into a surface with this
/// normal (a slope too steep to climb stops the walk; falling still slides
/// down it).
pub fn without_climb(velocity: Vec3, normal: Vec3) -> Vec3 {
    let flat = Vec3::new(normal.x, 0.0, normal.z).normalize_or_zero();
    let into = velocity.dot(flat);
    if into < 0.0 { velocity - flat * into } else { velocity }
}

/// Try Unity's step-up? Only for a move on the ground that isn't going up,
/// with a step offset, when something stopped it short of where it was going
/// (by more than the skin width).
pub fn should_try_step(step_offset: f32, grounded_before: bool, rising: bool, wanted: f32, progress: f32, skin: f32) -> bool {
    step_offset > 0.0 && grounded_before && !rising && wanted > skin && progress < wanted - skin
}

/// The stepped move is kept when it got further along the way (by more than
/// the skin width) than the plain one.
pub fn step_wins(plain_progress: f32, stepped_progress: f32, skin: f32) -> bool {
    stepped_progress > plain_progress + skin
}

/// Keep to the ground (down a step or a slope, up to the step offset)? Only
/// when it stood on ground before this move, isn't going up, and lost it.
pub fn should_snap(step_offset: f32, grounded_before: bool, rising: bool, grounded_now: bool) -> bool {
    step_offset > 0.0 && grounded_before && !rising && !grounded_now
}

/// What a move did to the ground contact.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GroundChange {
    Landed { fall_speed: f32 },
    LeftGround { jumped: bool },
}

/// From standing (`before`) to `after`, for a move whose vertical speed was
/// `vertical_speed`.
pub fn ground_change(before: bool, after: bool, vertical_speed: f32) -> Option<GroundChange> {
    match (before, after) {
        (false, true) => Some(GroundChange::Landed { fall_speed: (-vertical_speed).max(0.0) }),
        (true, false) => Some(GroundChange::LeftGround { jumped: vertical_speed > 0.0 }),
        _ => None,
    }
}

/// The push without its part going into a surface with this normal.
pub fn block_push(push: Vec3, normal: Vec3) -> Vec3 {
    let flat = Vec3::new(normal.x, 0.0, normal.z).normalize_or_zero();
    let into = push.dot(flat);
    if into < 0.0 { push - flat * into } else { push }
}

/// The push after `dt` seconds of slowing down at `deceleration`
/// (units/second²); it stops at zero.
pub fn decay_push(push: Vec3, deceleration: f32, dt: f32) -> Vec3 {
    let speed = push.length();
    if speed <= 0.0 {
        return Vec3::ZERO;
    }
    let left = (speed - deceleration.max(0.0) * dt).max(0.0);
    push * (left / speed)
}

/// How a [`CharacterController3d`] turns toward where it walks.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum Turning {
    /// At once (characters made before smooth turning keep this).
    #[default]
    Instant,
    /// At most this many degrees a second, like Unity's Starter Assets (the
    /// Third Person Player uses 720).
    Smooth { degrees_per_second: f32 },
}

/// The yaw (radians about +Y; 0 looks along -Z) an upright object facing
/// `d` has. `d` is flattened onto the ground.
pub fn direction_yaw(d: Vec3) -> f32 {
    (-d.x).atan2(-d.z)
}

/// Where `rotation` faces on the ground, as a yaw: its forward (-Z)
/// flattened. Looking straight down (or up), its screen-up is where it faces.
pub fn heading_yaw(rotation: Quat) -> f32 {
    let forward = rotation * Vec3::NEG_Z;
    if Vec2::new(forward.x, forward.z).length_squared() > 1e-6 {
        return direction_yaw(forward);
    }
    let up = rotation * Vec3::Y;
    direction_yaw(if forward.y < 0.0 { up } else { -up })
}

/// The Move action (x right, y forward) as a world direction on the ground,
/// for a viewer whose heading is `yaw` (0: forward is -Z).
pub fn relative_move(m: Vec2, yaw: f32) -> Vec3 {
    Quat::from_rotation_y(yaw) * Vec3::new(m.x, 0.0, -m.y)
}

/// `a` wrapped into -π..π.
pub fn wrap_angle(a: f32) -> f32 {
    (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// `current` turned toward `target` by at most `max_step` (radians), the
/// short way round.
pub fn turn_toward(current: f32, target: f32, max_step: f32) -> f32 {
    let diff = wrap_angle(target - current);
    if diff.abs() <= max_step { target } else { wrap_angle(current + max_step.copysign(diff)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-5
    }

    #[test]
    fn move_follows_the_viewers_heading() {
        // World axes: W is -Z, D is +X.
        assert!(close(relative_move(Vec2::Y, 0.0), Vec3::NEG_Z));
        assert!(close(relative_move(Vec2::X, 0.0), Vec3::X));
        // A camera turned a quarter left (looking along -X): W walks -X, D walks -Z.
        assert!(close(relative_move(Vec2::Y, FRAC_PI_2), Vec3::NEG_X));
        assert!(close(relative_move(Vec2::X, FRAC_PI_2), Vec3::NEG_Z));
    }

    #[test]
    fn heading_of_a_tilted_camera_is_flat() {
        // Looking along -X and 30° down.
        let rot = Quat::from_euler(EulerRot::YXZ, FRAC_PI_2, -30f32.to_radians(), 0.0);
        assert!((heading_yaw(rot) - FRAC_PI_2).abs() < 1e-5);
        // Straight down, screen-up toward -Z: heading -Z.
        let down = Quat::from_rotation_x(-FRAC_PI_2);
        assert!(heading_yaw(down).abs() < 1e-4, "{}", heading_yaw(down));
        assert!((direction_yaw(Vec3::X) + FRAC_PI_2).abs() < 1e-5, "+X is a quarter right");
    }

    #[test]
    fn turning_takes_the_short_way_and_stops_on_target() {
        assert_eq!(turn_toward(0.0, 0.5, 1.0), 0.5);
        assert!((turn_toward(0.0, 1.0, 0.25) - 0.25).abs() < 1e-6);
        // From 170° to -170°: 20° apart across ±180°, so it turns up past 180°.
        let next = turn_toward(170f32.to_radians(), -170f32.to_radians(), 5f32.to_radians());
        assert!((wrap_angle(next - 175f32.to_radians())).abs() < 1e-5, "{}", next.to_degrees());
        assert!((wrap_angle(3.0 * PI) - PI).abs() < 1e-5 || (wrap_angle(3.0 * PI) + PI).abs() < 1e-5);
    }

    #[test]
    fn defaults_keep_gravity_and_unitys_step() {
        let s = CharacterState::default();
        assert_eq!(s.gravity_scale, 1.0, "gravity is on until a game turns it off");
        assert_eq!(s.motion, None);
        assert!(s.collision_flags.none());
        let cc = CharacterController3d::default();
        assert_eq!(cc.step_offset, 0.3);
        assert_eq!(cc.skin_width, 0.01, "avian's own default, as before it was a setting");
    }

    #[test]
    fn contacts_are_classified_by_their_normal() {
        let ground = 50f32.to_radians().cos();
        assert_eq!(classify_contact(1.0, ground, false), HitSide::Below, "flat ground");
        assert_eq!(classify_contact(30f32.to_radians().cos(), ground, false), HitSide::Below, "a 30° ramp");
        assert_eq!(classify_contact(0.0, ground, false), HitSide::Sides, "a wall");
        assert_eq!(classify_contact(60f32.to_radians().cos(), ground, false), HitSide::Sides, "a 60° slope is too steep");
        assert_eq!(classify_contact(60f32.to_radians().cos(), ground, true), HitSide::Below, "a ledge's edge it is perched on");
        assert_eq!(classify_contact(0.0, ground, true), HitSide::Sides, "only an upward-facing edge can be a ledge top");
        assert_eq!(classify_contact(-1.0, ground, false), HitSide::Above, "a ceiling");
        assert_eq!(classify_contact(-0.3, ground, false), HitSide::Sides, "a wall leaning over it");
        assert!(is_steep(0.3, ground) && !is_steep(0.9, ground) && !is_steep(0.0, ground) && !is_steep(-0.5, ground));
    }

    #[test]
    fn flags_collect_every_side_touched() {
        let mut f = CollisionFlags::default();
        f.add(HitSide::Below);
        f.add(HitSide::Sides);
        assert_eq!(f, CollisionFlags { below: true, sides: true, above: false });
        assert!(!f.none());
    }

    #[test]
    fn a_hit_is_what_the_move_went_into() {
        assert!(pushed_into(Vec3::new(0.0, -0.3, 0.0), Vec3::Y), "gravity presses into the ground");
        assert!(!pushed_into(Vec3::new(0.0, 5.0, 0.0), Vec3::Y), "a jump leaves it");
        assert!(!pushed_into(Vec3::new(0.0, -0.3, 0.0), Vec3::X), "standing beside a wall isn't hitting it");
        assert!(pushed_into(Vec3::new(-4.0, -0.3, 0.0), Vec3::X), "walking into it is");
    }

    #[test]
    fn a_steep_slope_stops_the_walk_but_not_the_fall() {
        let n = Vec3::new(-0.9, 0.436, 0.0).normalize();
        // Walking +X into it: the horizontal push into the slope goes, the rest stays.
        let v = without_climb(Vec3::new(5.0, -0.3, 2.0), n);
        assert!(close(v, Vec3::new(0.0, -0.3, 2.0)), "{v}");
        // Walking away from it is untouched.
        assert!(close(without_climb(Vec3::new(-5.0, -0.3, 0.0), n), Vec3::new(-5.0, -0.3, 0.0)));
    }

    #[test]
    fn step_up_only_when_a_grounded_walk_is_stopped() {
        let skin = 0.01;
        // Walking 0.1 m this frame, stopped after 0.02 m by a ledge.
        assert!(should_try_step(0.3, true, false, 0.1, 0.02, skin));
        // Not in the air, not while jumping, not with the step off, not when it got where it was going.
        assert!(!should_try_step(0.3, false, false, 0.1, 0.02, skin));
        assert!(!should_try_step(0.3, true, true, 0.1, 0.02, skin));
        assert!(!should_try_step(0.0, true, false, 0.1, 0.02, skin));
        assert!(!should_try_step(0.3, true, false, 0.1, 0.095, skin));
        // Standing still: nothing to step over.
        assert!(!should_try_step(0.3, true, false, 0.0, 0.0, skin));
        // The step is taken only when it gets further.
        assert!(step_wins(0.02, 0.1, skin));
        assert!(!step_wins(0.02, 0.025, skin), "sliding along a wall: the step gains nothing");
    }

    #[test]
    fn keeps_to_the_ground_only_after_standing() {
        assert!(should_snap(0.3, true, false, false), "walked down a step");
        assert!(!should_snap(0.3, true, true, false), "jumped");
        assert!(!should_snap(0.3, false, false, false), "was falling already");
        assert!(!should_snap(0.3, true, false, true), "still on the ground");
        assert!(!should_snap(0.0, true, false, false), "step offset off: walks off ledges as before");
    }

    #[test]
    fn landing_and_leaving_the_ground() {
        assert_eq!(ground_change(false, true, -7.5), Some(GroundChange::Landed { fall_speed: 7.5 }));
        assert_eq!(ground_change(true, false, 6.0), Some(GroundChange::LeftGround { jumped: true }));
        assert_eq!(ground_change(true, false, -0.3), Some(GroundChange::LeftGround { jumped: false }));
        assert_eq!(ground_change(true, true, -0.3), None);
        assert_eq!(ground_change(false, false, -3.0), None);
    }

    #[test]
    fn a_push_slows_down_and_stops_at_walls() {
        let p = decay_push(Vec3::new(10.0, 0.0, 0.0), 20.0, 0.1);
        assert!(close(p, Vec3::new(8.0, 0.0, 0.0)), "{p}");
        assert_eq!(decay_push(Vec3::new(1.0, 0.0, 0.0), 20.0, 0.1), Vec3::ZERO, "stops, never reverses");
        assert_eq!(decay_push(Vec3::ZERO, 20.0, 0.1), Vec3::ZERO);
        // A wall facing -X stops the +X part only.
        assert!(close(block_push(Vec3::new(6.0, 0.0, 3.0), Vec3::NEG_X), Vec3::new(0.0, 0.0, 3.0)));
        // The ground doesn't stop a sideways push.
        assert!(close(block_push(Vec3::new(6.0, 0.0, 3.0), Vec3::Y), Vec3::new(6.0, 0.0, 3.0)));
    }

    #[test]
    fn an_impulse_pushes_sideways_and_launches_up() {
        let mut s = CharacterState { velocity: Vec3::new(0.0, -2.0, 0.0), ..default() };
        s.add_impulse(Vec3::new(4.0, 6.0, -1.0));
        assert_eq!(s.push, Vec3::new(4.0, 0.0, -1.0));
        assert_eq!(s.velocity.y, 4.0);
    }
}
