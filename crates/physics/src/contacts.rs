//! Contacts for game code, with Unity's names: [`CollisionEnter`],
//! [`CollisionExit`], [`TriggerEnter`] and [`TriggerExit`] (`OnCollisionEnter`
//! and friends), and [`PhysicsReady`] / [`physics_ready`] for "the physics
//! world has the colliders now".
//!
//! **One derivation.** avian reports a pair of colliders that started or
//! stopped touching once ([`CollisionStart`] / [`CollisionEnd`] messages, for
//! colliders with `CollisionEventsEnabled`, which every collider built from a
//! `Collider3d` has). [`report_contacts`] turns each into the news for both
//! sides, a [`Contact`] per object that hears it, in avian's order:
//!
//! - **Who hears it**: the side's rigid body object (the collider's own
//!   object when it has no `RigidBody3d`: a static collider is its own
//!   body) and, when the collider is a child of that body, the collider's
//!   object too. So a script on the body hears what any of its colliders
//!   touches, and a script on a child collider hears its own.
//! - **`other`**: the other side's rigid body object, or its collider when it
//!   has no body; **`other_collider`**: the other collider itself.
//! - **Trigger or collision**: a trigger when either collider is a sensor
//!   (`Collider3d::sensor`) when they start touching; the exit of a pair
//!   that started as a trigger is a trigger exit even when the sensor is gone.
//!
//! Each [`Contact`] is written as a message and sent as its typed entity event
//! targeted at that object (also written as a typed message). Rhai's
//! `on_collision` / `on_trigger` / `on_collision_exit` / `on_trigger_exit`
//! read the [`Contact`] messages (`editor_scripting::physics`), so Rust and
//! Rhai hear the same thing. It runs in `Update` in
//! [`PhysicsSetupSystems::Contacts`] (Play only, before `Apply`): the steps
//! since the last frame, all starts then all ends.
//!
//! **Ready.** Colliders built from `Collider3d` (on Play's first frame, after
//! a scene switch, for an instantiated object, when a model's mesh arrives)
//! get their place in avian's query tree in the next physics step; a raycast
//! before it misses them. [`PhysicsWarmup`] follows that explicitly: Play
//! starts it, the setup pass that built colliders moves it to
//! `AwaitingStep`, and the physics step after that makes it `Ready` and
//! sends [`PhysicsReady`] (a message and a global event).

use avian3d::prelude::*;
use bevy::ecs::message::MessageCursor;
use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use editor_runtime::SimulationState;

use crate::PhysicsSetupSystems;

pub(crate) fn build(app: &mut App) {
    app.init_resource::<ContactTracker>()
        .init_resource::<PhysicsWarmup>()
        .add_message::<Contact>()
        .add_message::<CollisionEnter>()
        .add_message::<CollisionExit>()
        .add_message::<TriggerEnter>()
        .add_message::<TriggerExit>()
        .add_message::<PhysicsReady>()
        .add_systems(Update, report_contacts.in_set(PhysicsSetupSystems::Contacts))
        // Only when a step really ran: the physics schedule runs its systems
        // only then.
        .add_systems(PhysicsSchedule, finish_warmup.in_set(PhysicsStepSystems::Last))
        .add_systems(OnEnter(SimulationState::Playing), begin_play)
        .add_systems(OnEnter(SimulationState::Editing), end_play);
}

// ---------------------------------------------------------------------------
// The events
// ---------------------------------------------------------------------------

/// Unity's `OnCollisionEnter`: the object `entity` started touching `other`
/// (neither collider is a sensor). Targeted at the object that hears it (see
/// the module docs: the rigid body's object, and a child collider's object
/// too), also written as a message.
///
/// ```ignore
/// #[observer]
/// fn hit(hit: On<CollisionEnter>, mut balls: Query<&mut Ball>, names: Query<NameOrEntity>) {
///     let Ok(mut ball) = balls.get_mut(hit.entity) else { return };
///     ball.hits += 1;
///     info!("hit {}", names.get(hit.other).unwrap());
/// }
/// ```
///
/// The contact points and impulses are avian's: `Collisions::get(hit.collider,
/// hit.other_collider)` while they touch.
#[derive(EntityEvent, Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollisionEnter {
    /// The object that hears it (a script's own object).
    pub entity: Entity,
    /// Its collider that touched: `entity` itself or a child collider of its body.
    pub collider: Entity,
    /// What it touched: the other collider's rigid body object, or that
    /// collider when it has no body (Unity's `collision.gameObject` of the
    /// `rigidbody`).
    pub other: Entity,
    /// The other collider (Unity's `collision.collider`).
    pub other_collider: Entity,
}

/// Unity's `OnCollisionExit`: they stopped touching (or one of them was
/// removed: then `other` may be gone). Same targets and fields as [`CollisionEnter`].
#[derive(EntityEvent, Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollisionExit {
    pub entity: Entity,
    pub collider: Entity,
    pub other: Entity,
    pub other_collider: Entity,
}

/// Unity's `OnTriggerEnter`: `entity` started overlapping `other` and one of
/// the two colliders is a sensor (`Collider3d::sensor`). Both sides hear it:
/// the trigger zone (`other` is what came in) and what came in (`other` is
/// the zone). Same targets and fields as [`CollisionEnter`].
///
/// ```ignore
/// #[observer]
/// fn entered(hit: On<TriggerEnter>, zones: Query<(), With<TriggerZone>>, names: Query<NameOrEntity>) {
///     if zones.contains(hit.entity) {
///         info!("'{}' entered", names.get(hit.other).unwrap());
///     }
/// }
/// ```
#[derive(EntityEvent, Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerEnter {
    pub entity: Entity,
    pub collider: Entity,
    pub other: Entity,
    pub other_collider: Entity,
}

/// Unity's `OnTriggerExit`: a trigger overlap ended (also when the sensor or
/// the other object was removed). Same targets and fields as [`CollisionEnter`].
#[derive(EntityEvent, Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerExit {
    pub entity: Entity,
    pub collider: Entity,
    pub other: Entity,
    pub other_collider: Entity,
}

/// Which of the four a [`Contact`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContactKind {
    CollisionEnter,
    CollisionExit,
    TriggerEnter,
    TriggerExit,
}

impl ContactKind {
    /// A start or an end (`ended`) of a trigger or a collision.
    pub fn of(trigger: bool, ended: bool) -> Self {
        match (trigger, ended) {
            (false, false) => Self::CollisionEnter,
            (false, true) => Self::CollisionExit,
            (true, false) => Self::TriggerEnter,
            (true, true) => Self::TriggerExit,
        }
    }

    /// One of the two colliders is a sensor.
    pub fn is_trigger(self) -> bool {
        matches!(self, Self::TriggerEnter | Self::TriggerExit)
    }

    /// They stopped touching.
    pub fn is_exit(self) -> bool {
        matches!(self, Self::CollisionExit | Self::TriggerExit)
    }
}

/// Every contact change as one message stream, in order: what the four
/// typed events say, with its [`ContactKind`]. For code that wants all of
/// them in one place (Rhai's callbacks read this).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contact {
    /// The object that hears it.
    pub entity: Entity,
    /// Its collider that touched (`entity`, or a child collider of its body).
    pub collider: Entity,
    /// The other side's rigid body object, or its collider without a body.
    pub other: Entity,
    /// The other collider.
    pub other_collider: Entity,
    pub kind: ContactKind,
}

/// One pair's change as avian reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PairChange {
    collider1: Entity,
    collider2: Entity,
    body1: Option<Entity>,
    body2: Option<Entity>,
    ended: bool,
}

impl PairChange {
    /// The pair, the same way round whichever side avian put first.
    fn key(&self) -> (Entity, Entity) {
        if self.collider1 < self.collider2 { (self.collider1, self.collider2) } else { (self.collider2, self.collider1) }
    }

    /// The news for both sides (see the module docs for who hears it), in
    /// order: side 1's body, side 1's collider (when another object), then side 2's.
    fn contacts(&self, trigger: bool) -> Vec<Contact> {
        let kind = ContactKind::of(trigger, self.ended);
        let (a, b) = (self.body1.unwrap_or(self.collider1), self.body2.unwrap_or(self.collider2));
        let mut out = Vec::with_capacity(4);
        for (me, my_collider, other, other_collider) in [(a, self.collider1, b, self.collider2), (b, self.collider2, a, self.collider1)] {
            out.push(Contact { entity: me, collider: my_collider, other, other_collider, kind });
            if my_collider != me {
                out.push(Contact { entity: my_collider, collider: my_collider, other, other_collider, kind });
            }
        }
        out
    }
}

/// avian's contact messages not yet turned into [`Contact`]s, and the
/// touching pairs that are triggers (an exit is one too, though its sensor
/// may be gone by then).
#[derive(Resource, Default)]
pub(crate) struct ContactTracker {
    start: MessageCursor<CollisionStart>,
    end: MessageCursor<CollisionEnd>,
    trigger_pairs: HashSet<(Entity, Entity)>,
}

impl ContactTracker {
    /// Whether the change is a trigger's: at a start, a sensor on either
    /// collider (remembered for the end); at an end, a remembered trigger
    /// pair or a sensor still there.
    fn is_trigger(&mut self, change: &PairChange, is_sensor: impl Fn(Entity) -> bool) -> bool {
        let sensor = is_sensor(change.collider1) || is_sensor(change.collider2);
        if change.ended {
            self.trigger_pairs.remove(&change.key()) || sensor
        } else {
            if sensor {
                self.trigger_pairs.insert(change.key());
            }
            sensor
        }
    }

    /// A new Play: what avian reported before it (Stop's removals) is not news.
    fn skip_to_end(&mut self, started: Option<&Messages<CollisionStart>>, ended: Option<&Messages<CollisionEnd>>) {
        if let Some(m) = started {
            self.start.clear(m);
        }
        if let Some(m) = ended {
            self.end.clear(m);
        }
        self.trigger_pairs.clear();
    }
}

/// avian's starts and ends since the last frame → [`Contact`] messages and
/// the typed events and messages (see the module docs).
#[allow(clippy::too_many_arguments)]
fn report_contacts(
    mut tracker: ResMut<ContactTracker>,
    started: Res<Messages<CollisionStart>>,
    ended: Res<Messages<CollisionEnd>>,
    sensors: Query<(), With<Sensor>>,
    mut contacts: MessageWriter<Contact>,
    mut collision_enter: MessageWriter<CollisionEnter>,
    mut collision_exit: MessageWriter<CollisionExit>,
    mut trigger_enter: MessageWriter<TriggerEnter>,
    mut trigger_exit: MessageWriter<TriggerExit>,
    mut commands: Commands,
) {
    let tracker = &mut *tracker;
    let mut changes: Vec<PairChange> = tracker
        .start
        .read(&started)
        .map(|e| PairChange { collider1: e.collider1, collider2: e.collider2, body1: e.body1, body2: e.body2, ended: false })
        .collect();
    changes.extend(
        tracker
            .end
            .read(&ended)
            .map(|e| PairChange { collider1: e.collider1, collider2: e.collider2, body1: e.body1, body2: e.body2, ended: true }),
    );
    for change in changes {
        let trigger = tracker.is_trigger(&change, |e| sensors.contains(e));
        for c in change.contacts(trigger) {
            contacts.write(c);
            let (entity, collider, other, other_collider) = (c.entity, c.collider, c.other, c.other_collider);
            match c.kind {
                ContactKind::CollisionEnter => {
                    let e = CollisionEnter { entity, collider, other, other_collider };
                    collision_enter.write(e);
                    commands.trigger(e);
                }
                ContactKind::CollisionExit => {
                    let e = CollisionExit { entity, collider, other, other_collider };
                    collision_exit.write(e);
                    commands.trigger(e);
                }
                ContactKind::TriggerEnter => {
                    let e = TriggerEnter { entity, collider, other, other_collider };
                    trigger_enter.write(e);
                    commands.trigger(e);
                }
                ContactKind::TriggerExit => {
                    let e = TriggerExit { entity, collider, other, other_collider };
                    trigger_exit.write(e);
                    commands.trigger(e);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Physics is ready
// ---------------------------------------------------------------------------

/// Sent after the physics step that first had the colliders the setup built
/// (Play's first ones, a switched-to scene's, an instantiated object's, a
/// model's when its mesh arrived): queries (`PhysicsQueries`) see them from
/// now on. A message and a global event:
///
/// ```ignore
/// #[observer]
/// fn look_down(_: On<PhysicsReady>, physics: PhysicsQueries, balls: Query<(Entity, &Transform), With<Ball>>) { .. }
/// ```
///
/// It comes again whenever new colliders were built; use [`physics_ready`]
/// for "every collider built so far is in".
#[derive(Event, Message, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhysicsReady;

/// Where the physics world is on its way to having the setup's colliders:
/// one explicit state, moved by Play, the setup pass and the physics step.
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicsWarmup {
    /// Not playing (or before the first Play).
    #[default]
    Off,
    /// Play started; the setup (`PhysicsSetupSystems::Apply`) has not built
    /// the scene's colliders yet.
    AwaitingSetup,
    /// Colliders were built and no physics step has run since.
    AwaitingStep,
    /// Every collider the setup built has been through a physics step.
    Ready,
}

impl PhysicsWarmup {
    /// Play started: from `Off` a new Play begins; resuming from Pause (any
    /// other state) changes nothing.
    pub fn after_play_start(self) -> Option<Self> {
        (self == Self::Off).then_some(Self::AwaitingSetup)
    }

    /// The setup pass ran (`built`: it built colliders): Play's first pass
    /// always moves on (a scene without colliders is ready after one step);
    /// later ones only when they built something.
    pub fn after_setup(self, built: bool) -> Option<Self> {
        match self {
            Self::AwaitingSetup => Some(Self::AwaitingStep),
            Self::Ready if built => Some(Self::AwaitingStep),
            _ => None,
        }
    }

    /// A physics step ran: what was waiting for it is in.
    pub fn after_step(self) -> Option<Self> {
        (self == Self::AwaitingStep).then_some(Self::Ready)
    }
}

/// Run condition: every collider the physics setup built from `Collider3d`
/// has been through a physics step, so raycasts and overlaps see it (false
/// while editing, and from Play until its first step with the scene's
/// colliders): `#[system(Update, run_if = physics_ready)]`.
pub fn physics_ready(warmup: Option<Res<PhysicsWarmup>>) -> bool {
    warmup.is_some_and(|w| *w == PhysicsWarmup::Ready)
}

/// A physics step ran (this system is in avian's `PhysicsSchedule`).
fn finish_warmup(mut warmup: ResMut<PhysicsWarmup>, mut ready: MessageWriter<PhysicsReady>, mut commands: Commands) {
    if let Some(next) = warmup.after_step() {
        *warmup = next;
        ready.write(PhysicsReady);
        commands.trigger(PhysicsReady);
    }
}

/// Play started (or resumed: then nothing changes).
fn begin_play(
    mut warmup: ResMut<PhysicsWarmup>,
    mut tracker: ResMut<ContactTracker>,
    started: Option<Res<Messages<CollisionStart>>>,
    ended: Option<Res<Messages<CollisionEnd>>>,
) {
    let Some(next) = warmup.after_play_start() else { return };
    *warmup = next;
    tracker.skip_to_end(started.as_deref(), ended.as_deref());
}

/// Stop.
fn end_play(mut warmup: ResMut<PhysicsWarmup>) {
    if *warmup != PhysicsWarmup::Off {
        *warmup = PhysicsWarmup::Off;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;

    use super::*;

    const STEP: f32 = 1.0 / 64.0;

    fn e(n: u32) -> Entity {
        Entity::from_raw_u32(n).unwrap()
    }

    #[test]
    fn both_sides_hear_it_on_the_body_and_on_a_child_collider() {
        // Side 1: a child collider (1) of a body (10); side 2: a static collider (2) that is its own body.
        let change = PairChange { collider1: e(1), collider2: e(2), body1: Some(e(10)), body2: Some(e(2)), ended: false };
        let kind = ContactKind::CollisionEnter;
        assert_eq!(
            change.contacts(false),
            vec![
                Contact { entity: e(10), collider: e(1), other: e(2), other_collider: e(2), kind },
                Contact { entity: e(1), collider: e(1), other: e(2), other_collider: e(2), kind },
                Contact { entity: e(2), collider: e(2), other: e(10), other_collider: e(1), kind },
            ]
        );
        // A collider without a body is the object itself.
        let loose = PairChange { collider1: e(3), collider2: e(4), body1: None, body2: None, ended: true };
        let kind = ContactKind::TriggerExit;
        assert_eq!(
            loose.contacts(true),
            vec![
                Contact { entity: e(3), collider: e(3), other: e(4), other_collider: e(4), kind },
                Contact { entity: e(4), collider: e(4), other: e(3), other_collider: e(3), kind },
            ]
        );
    }

    #[test]
    fn a_trigger_pair_ends_as_a_trigger_after_its_sensor_is_gone() {
        let mut tracker = ContactTracker::default();
        let start = PairChange { collider1: e(5), collider2: e(1), body1: None, body2: None, ended: false };
        assert!(tracker.is_trigger(&start, |c| c == e(5)), "5 is a sensor");
        // Avian may name the pair the other way round at the end; the sensor is gone by then.
        let end = PairChange { collider1: e(1), collider2: e(5), body1: None, body2: None, ended: true };
        assert!(tracker.is_trigger(&end, |_| false));
        assert!(tracker.trigger_pairs.is_empty(), "forgotten after the end");
        // Two plain colliders: a collision.
        let plain = PairChange { collider1: e(2), collider2: e(3), body1: None, body2: None, ended: false };
        assert!(!tracker.is_trigger(&plain, |_| false));
        assert_eq!(ContactKind::of(true, false), ContactKind::TriggerEnter);
        assert!(ContactKind::CollisionExit.is_exit() && !ContactKind::CollisionExit.is_trigger());
    }

    #[test]
    fn warmup_goes_from_play_through_the_setup_and_a_step_to_ready() {
        use PhysicsWarmup::*;
        assert_eq!(Off.after_play_start(), Some(AwaitingSetup));
        assert_eq!(Ready.after_play_start(), None, "resuming from Pause");
        assert_eq!(AwaitingSetup.after_step(), None, "a step before the setup built anything");
        assert_eq!(AwaitingSetup.after_setup(false), Some(AwaitingStep), "a scene without colliders");
        assert_eq!(AwaitingStep.after_setup(true), None);
        assert_eq!(AwaitingStep.after_step(), Some(Ready));
        assert_eq!(Ready.after_setup(false), None);
        assert_eq!(Ready.after_setup(true), Some(AwaitingStep), "new colliders wait for a step");
        assert_eq!(Off.after_setup(true), None);
    }

    #[derive(Resource, Default)]
    struct Heard(Vec<(ContactKind, Entity, Entity, Entity)>);

    /// avian alone (no gravity), one physics step per `update`, and this module.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::mesh::MeshPlugin, TransformPlugin, PhysicsPlugins::default()));
        build(&mut app);
        app.insert_resource(Gravity(Vec3::ZERO));
        app.insert_resource(Time::<Fixed>::from_duration(Duration::from_secs_f32(STEP)));
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(STEP)));
        app.init_resource::<Heard>();
        app.add_observer(|hit: On<TriggerEnter>, mut heard: ResMut<Heard>| {
            heard.0.push((ContactKind::TriggerEnter, hit.entity, hit.other, hit.other_collider));
        });
        app.add_observer(|hit: On<TriggerExit>, mut heard: ResMut<Heard>| {
            heard.0.push((ContactKind::TriggerExit, hit.entity, hit.other, hit.other_collider));
        });
        app.add_observer(|hit: On<CollisionEnter>, mut heard: ResMut<Heard>| {
            heard.0.push((ContactKind::CollisionEnter, hit.entity, hit.other, hit.other_collider));
        });
        app.finish();
        app
    }

    fn heard(app: &mut App) -> Vec<(ContactKind, Entity, Entity, Entity)> {
        let mut v = std::mem::take(&mut app.world_mut().resource_mut::<Heard>().0);
        v.sort_by_key(|(k, target, ..)| (k.is_exit(), *target));
        v
    }

    /// Update until something was heard (a few steps at most).
    fn until_heard(app: &mut App) {
        for _ in 0..10 {
            app.update();
            if !app.world().resource::<Heard>().0.is_empty() {
                return;
            }
        }
        panic!("no contact was reported");
    }

    #[test]
    fn a_ball_in_a_trigger_zone_enters_and_exits_on_the_body_its_collider_and_the_zone() {
        let mut app = app();
        let zone = app.world_mut().spawn((RigidBody::Static, Collider::cuboid(4.0, 4.0, 4.0), Sensor, CollisionEventsEnabled, Transform::default())).id();
        let ball = app.world_mut().spawn((RigidBody::Dynamic, Transform::default())).id();
        let ball_collider = app.world_mut().spawn((Collider::sphere(0.5), CollisionEventsEnabled, Transform::default(), ChildOf(ball))).id();
        until_heard(&mut app);
        // Written this frame: the same three as Contact messages.
        let contacts: Vec<Contact> = app.world().resource::<Messages<Contact>>().iter_current_update_messages().copied().collect();
        assert_eq!(contacts.len(), 3);
        assert!(contacts.iter().all(|c| c.kind == ContactKind::TriggerEnter));
        let mut expected = vec![
            (ContactKind::TriggerEnter, zone, ball, ball_collider),
            (ContactKind::TriggerEnter, ball, zone, zone),
            (ContactKind::TriggerEnter, ball_collider, zone, zone),
        ];
        expected.sort_by_key(|(k, target, ..)| (k.is_exit(), *target));
        assert_eq!(heard(&mut app), expected);
        // The zone goes: its sensor with it, still a trigger exit for all three.
        app.world_mut().despawn(zone);
        app.update();
        let mut expected = vec![
            (ContactKind::TriggerExit, zone, ball, ball_collider),
            (ContactKind::TriggerExit, ball, zone, zone),
            (ContactKind::TriggerExit, ball_collider, zone, zone),
        ];
        expected.sort_by_key(|(k, target, ..)| (k.is_exit(), *target));
        assert_eq!(heard(&mut app), expected);
    }

    #[test]
    fn two_solid_colliders_collide() {
        let mut app = app();
        let floor = app.world_mut().spawn((RigidBody::Static, Collider::cuboid(10.0, 1.0, 10.0), CollisionEventsEnabled, Transform::default())).id();
        let crate_box = app
            .world_mut()
            .spawn((RigidBody::Dynamic, Collider::cuboid(1.0, 1.0, 1.0), CollisionEventsEnabled, Transform::from_xyz(0.0, 0.95, 0.0)))
            .id();
        until_heard(&mut app);
        let mut expected = vec![(ContactKind::CollisionEnter, floor, crate_box, crate_box), (ContactKind::CollisionEnter, crate_box, floor, floor)];
        expected.sort_by_key(|(k, target, ..)| (k.is_exit(), *target));
        assert_eq!(heard(&mut app), expected);
    }

    #[test]
    fn the_step_after_the_setup_sends_physics_ready() {
        let mut app = app();
        app.update();
        assert!(app.world().resource::<Messages<PhysicsReady>>().is_empty(), "nothing was waiting");
        app.insert_resource(PhysicsWarmup::AwaitingStep);
        app.update();
        assert_eq!(*app.world().resource::<PhysicsWarmup>(), PhysicsWarmup::Ready);
        assert_eq!(app.world().resource::<Messages<PhysicsReady>>().len(), 1);
        app.update();
        assert_eq!(app.world().resource::<Messages<PhysicsReady>>().iter_current_update_messages().count(), 0, "once");
    }
}
