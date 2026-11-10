//! The per-frame loop: run each playing entity's `start` / `update` /
//! `on_message`, apply what the scripts changed, and the Inspector's variable text.

use super::*;
use editor_runtime::scene_switch::SceneSwitch;

/// The game's window (cursor, size) and main camera for this frame's
/// scripts: the primary `GameCamera`, else the active game camera with the
/// highest order (the editor's own cameras are `EditorOnly`); the same as
/// Rust's `GameScreen` (`main_camera_rank`).
fn screen_snapshot(world: &mut World) -> ScreenSnapshot {
    let mut windows = world.query_filtered::<&Window, With<bevy::window::PrimaryWindow>>();
    let (cursor, size, fullscreen) = windows
        .iter(world)
        .next()
        .map(|w| (w.cursor_position(), w.size(), w.mode != bevy::window::WindowMode::Windowed))
        .unwrap_or_default();
    let mut cameras = world.query_filtered::<(&Camera, &GlobalTransform, Option<&editor_runtime::GameCamera>), Without<EditorOnly>>();
    let camera = cameras
        .iter(world)
        .max_by_key(|(c, _, gc)| editor_runtime::game_screen_param::main_camera_rank(c, *gc))
        .map(|(c, t, _)| (c.clone(), *t));
    ScreenSnapshot { cursor, size, camera, fullscreen }
}

/// Snapshot the scripts' view of the entities `F` matches (only those in
/// `only`, when given) into `out` (name, family, transform, color,
/// visibility, tag).
fn snapshot_entities<F: bevy::ecs::query::QueryFilter>(world: &mut World, out: &mut HashMap<u64, EntityData>, only: Option<&[Entity]>) {
    let mut q = world.query_filtered::<
        (
            Entity,
            Option<&Name>,
            &Transform,
            Option<&MaterialSpec>,
            Option<&Visibility>,
            Option<&ChildOf>,
            Option<&Children>,
            Option<&editor_runtime::Tag>,
        ),
        (Without<EditorOnly>, F),
    >();
    let world: &World = world;
    #[allow(clippy::type_complexity)]
    let mut put = |(e, name, t, mat, vis, parent, children, tag): (
        Entity,
        Option<&Name>,
        &Transform,
        Option<&MaterialSpec>,
        Option<&Visibility>,
        Option<&ChildOf>,
        Option<&Children>,
        Option<&editor_runtime::Tag>,
    )| {
        out.insert(
            e.to_bits(),
            EntityData {
                name: name.map(|n| n.as_str().to_string()).unwrap_or_default(),
                tag: tag.map_or(editor_runtime::UNTAGGED, |t| t.0.as_str()).to_string(),
                // A model's glTF scene root is skipped (like the Hierarchy):
                // `find("Armature/Hips")` and `parent` go from the model
                // object straight to its top nodes.
                parent: parent.and_then(|_| editor_runtime::prefab_overrides::shown_parent(world, e)).map(|p| p.to_bits()),
                children: children
                    .map(|_| editor_runtime::prefab_overrides::shown_children(world, e).iter().map(|c| c.to_bits()).collect())
                    .unwrap_or_default(),
                transform: *t,
                parent_world: parent
                    .and_then(|p| world.get::<GlobalTransform>(p.parent()))
                    .map(|g| g.compute_transform())
                    .unwrap_or_default(),
                color: mat.map(|m| m.base_color),
                visible: vis.is_none_or(|v| *v != Visibility::Hidden),
                instance_wrapper: world.get::<editor_runtime::Prefab>(e).is_some()
                    && name.is_some_and(|n| children.is_some_and(|ch| ch.iter().any(|c| world.get::<Name>(c) == Some(n)))),
                ..default()
            },
        );
    };
    match only {
        Some(list) => q.iter_many(world, list.iter().copied()).for_each(&mut put),
        None => q.iter(world).for_each(&mut put),
    }
}

/// What the snapshot reads, changed since the scripts last ran (an
/// exclusive system's change ticks are its own). A moved parent changes its
/// children's `GlobalTransform`, so their `parent_world` follows.
type SnapshotChanged = Or<(
    Changed<Transform>,
    Changed<GlobalTransform>,
    Changed<Name>,
    Changed<MaterialSpec>,
    Changed<Visibility>,
    Changed<ChildOf>,
    Changed<Children>,
    Changed<editor_runtime::Tag>,
)>;

pub(super) fn has_fn(ast: &AST, name: &str) -> bool {
    ast.iter_functions().any(|f| f.name == name)
}

/// Call `f` (`start`, `update`, `on_message`, a collision callback, a timer's
/// function) if the script defines it, with the debugger's stops; an error
/// goes to the Console once and into `error` for the entity.
#[allow(clippy::too_many_arguments)]
fn call_hook(
    host: &mut ScriptHost,
    ast: &AST,
    scope: &mut Scope,
    this: &mut Dynamic,
    path: &str,
    f: &str,
    args: impl rhai::FuncArgs,
    error: &mut Option<String>,
    hit: &mut Option<ScriptTrace>,
) {
    if !has_fn(ast, f) {
        return;
    }
    let opts = CallFnOptions::new().eval_ast(false).bind_this_ptr(this);
    host.begin_call(f);
    if let Err(er) = host.runner().call_fn_with_options::<Dynamic>(opts, scope, ast, f, args) {
        let msg = format!("{path}: {f}(): {er}");
        host.log_error_once(&format!("{path}#{f}"), msg.clone());
        *error = Some(msg);
    }
    host.end_call(hit);
}

/// Exclusive system: run every script once per frame.
pub fn run_scripts(world: &mut World) {
    let root = world.resource::<ScriptRoot>().0.clone();
    let (now, dt) = {
        let t = world.resource::<Time>();
        (t.elapsed_secs_f64(), t.delta_secs_f64())
    };

    // Scripted entities (add instance state where missing).
    let mut q = world.query_filtered::<(Entity, &Script, Option<&ScriptInstance>), Without<EditorOnly>>();
    let mut scripted: Vec<(Entity, String, bool)> =
        q.iter(world).map(|(e, s, i)| (e, s.path.trim().to_string(), i.is_some())).collect();
    // Project Settings ▸ Script Execution Order (Unity's): start() and
    // update() follow it; the query's own order is the ECS storage's.
    let order = world.get_resource::<editor_runtime::project::GameSettings>().map(|s| s.script_order.as_slice()).unwrap_or_default();
    editor_runtime::project::script_run_order(&mut scripted, order);
    let script_params: HashMap<u64, editor_runtime::ScriptParams> = q
        .iter(world)
        .filter(|(_, s, _)| !s.params.0.is_empty())
        .map(|(e, s, _)| (e.to_bits(), s.params.clone()))
        .collect();
    // Functions engine code asked for (UI controls…), per entity, in order.
    let mut calls: HashMap<Entity, Vec<(String, Vec<serde_json::Value>)>> = HashMap::new();
    // (Worlds built without the scripting plugin, such as unit tests, have no queue.)
    if let Some(mut queue) = world.get_resource_mut::<Messages<crate::ScriptCall>>() {
        for c in queue.drain() {
            calls.entry(c.entity).or_default().push((c.function, c.args));
        }
    }
    if scripted.is_empty() {
        // This run still advances the change ticks: rebuild the snapshot whole next time.
        world.resource_mut::<ScriptHost>().snapshot_stale = true;
        return;
    }
    for (e, _, has_instance) in &scripted {
        if !has_instance {
            world.entity_mut(*e).insert(ScriptInstance::default());
        }
    }

    // Snapshot the world for scripts.
    world.resource_scope::<ScriptHost, _>(|world, mut host| {
        let t_snapshot = std::time::Instant::now();
        // Compile first, so we know which physics data the scripts need.
        #[cfg(feature = "physics")]
        let needs_colliders = scripted.iter().any(|(_, path, _)| {
            !path.is_empty() && host.ast(&root, path).is_ok() && host.collider_query_paths.contains(path)
        });
        #[cfg(feature = "physics")]
        let collisions = physics::collect_collisions(world);
        #[cfg(feature = "physics")]
        let controller_news = physics::collect_controller_news(world);
        // Animation events Animators passed since the scripts last ran: on_anim_event(name, arg).
        let anim_events = crate::animator::collect_events(world);
        // Root motion of Animators "Handled by Script": on_animator_move(delta_pos, delta_rot).
        let anim_moves = crate::animator::collect_moves(world);
        // NavMesh agents starting / finishing off-mesh links.
        let link_news = crate::nav::collect_link_news(world);
        // Particle collisions and stopped particle systems.
        let particle_news = crate::particles::collect_news(world);
        let play_time = now - *host.play_start.get_or_insert(now);
        // Breakpoints are armed while some are set and no trace is being looked at.
        {
            let bps = world.get_resource::<ScriptBreakpoints>().map(|b| b.all_with_options()).unwrap_or_default();
            let looking = world.get_resource::<ScriptDebugSession>().is_some_and(|s| s.trace.is_some());
            let mut g = debug::dlock(&host.dbg);
            g.armed = !bps.is_empty() && !looking;
            g.breakpoints = bps;
            g.recording = None;
        }
        let mut hit: Option<ScriptTrace> = None;
        // The entity snapshot is kept across frames: rebuilt whole when stale
        // (see `snapshot_stale`); otherwise only what changed since the
        // scripts last ran, plus what lost a part (`SnapshotRemovals`: change
        // detection doesn't see removals), is refreshed (0.73 ms a frame for
        // 3000 objects when it was rebuilt every frame). A scene switch needs
        // nothing more: its despawns leave the snapshot below, its spawns
        // are new.
        let full_snapshot = std::mem::take(&mut host.snapshot_stale);
        let removed: Vec<Entity> =
            world.get_resource_mut::<crate::SnapshotRemovals>().map(|mut r| std::mem::take(&mut r.0)).unwrap_or_default();
        {
            let mut ctx = lock(&host.ctx);
            ctx.destroy.clear();
            ctx.spawns.clear();
            ctx.reparents.clear();
            ctx.next_pending = PENDING_BASE;
            ctx.time = now;
            ctx.dt = dt;
            ctx.component_ops.clear();
            ctx.messages.clear();
            ctx.play_time = play_time;
            ctx.params = script_params;
            ctx.current_scene = world.get_resource::<SceneSwitch>().map(|s| s.current.clone()).unwrap_or_default();
            // The scenes in the build, for load_scene(index): at a Play's first
            // run and when the project's settings change.
            if let Some(s) = world.get_resource_ref::<editor_runtime::project::GameSettings>()
                && (full_snapshot || s.is_changed())
            {
                ctx.scenes_in_build = s.scenes_in_build.clone();
                #[cfg(feature = "physics")]
                {
                    ctx.phys.layers = s.physics.clone();
                }
            }
            ctx.scene_request = None;
            ctx.quit = false;
            if full_snapshot {
                ctx.entities.clear();
                snapshot_entities::<()>(world, &mut ctx.entities, None);
            } else {
                // Last frame's placeholders for instantiated objects, and what is gone.
                let transform = world.component_id::<Transform>();
                let editor_only = world.component_id::<EditorOnly>();
                ctx.entities.retain(|id, _| {
                    *id < PENDING_BASE
                        && Entity::try_from_bits(*id).is_some_and(|e| {
                            world.get_entity(e).is_ok_and(|er| {
                                transform.is_some_and(|t| er.contains_id(t)) && !editor_only.is_some_and(|x| er.contains_id(x))
                            })
                        })
                });
                snapshot_entities::<SnapshotChanged>(world, &mut ctx.entities, None);
                if !removed.is_empty() {
                    snapshot_entities::<()>(world, &mut ctx.entities, Some(&removed));
                }
            }
            let keys = world.resource::<ButtonInput<KeyCode>>();
            ctx.keys_down = keys.get_pressed().map(|k| format!("{k:?}")).collect();
            ctx.keys_just = keys.get_just_pressed().map(|k| format!("{k:?}")).collect();
            ctx.actions = world
                .get_resource::<editor_runtime::input_actions::InputActions>()
                .map(|a| a.states().to_vec())
                .unwrap_or_default();
            crate::player::snapshot(world, &mut ctx.player, full_snapshot);
            crate::mixer::snapshot(world, &mut ctx.mixer, full_snapshot);
            let mouse = world.resource::<ButtonInput<MouseButton>>();
            ctx.mouse_down = mouse.get_pressed().map(|b| format!("{b:?}")).collect();
            ctx.mouse_just = mouse.get_just_pressed().map(|b| format!("{b:?}")).collect();
            ctx.mouse_delta = world
                .get_resource::<bevy::input::mouse::AccumulatedMouseMotion>()
                .map(|m| m.delta)
                .unwrap_or_default();
            ctx.screen = screen_snapshot(world);
            ctx.cursor_lock = None;
            ctx.fullscreen_request = None;
            // Per-entity variables live in ScriptInstance: moved in for the
            // frame and back after it (a deep clone each frame cost the most
            // for scripts with big state).
            ctx.vars.clear();
            ctx.timers.clear();
            for (e, _, _) in &scripted {
                if let Some(mut inst) = world.get_mut::<ScriptInstance>(*e) {
                    let inst = inst.bypass_change_detection();
                    ctx.vars.insert(e.to_bits(), std::mem::take(&mut inst.vars));
                    if !inst.timers.is_empty() {
                        ctx.timers.insert(e.to_bits(), std::mem::take(&mut inst.timers));
                    }
                }
            }
            crate::animator::snapshot(world, &mut ctx.anim);
            crate::nav::snapshot(world, &mut ctx.nav);
            crate::effects::snapshot(world, &mut ctx.effects);
            crate::particles::snapshot(world, &mut ctx.particles);
            #[cfg(feature = "physics")]
            physics::snapshot(world, &mut ctx, needs_colliders);
        }

        let t_run = std::time::Instant::now();
        let snapshot_entities = lock(&host.ctx).entities.len();
        // Run scripts.
        let mut started_now: Vec<Entity> = Vec::new();
        let mut frame_errors: HashMap<Entity, String> = HashMap::new();
        let mut frame_costs: HashMap<Entity, f32> = HashMap::new();
        for (e, path, _) in &scripted {
            if path.is_empty() {
                continue;
            }
            let ast = match host.ast(&root, path) {
                Ok(a) => a,
                Err(msg) => {
                    frame_errors.insert(*e, msg.clone());
                    host.log_error_once(path, msg);
                    continue;
                }
            };
            let timer = std::time::Instant::now();
            let (started, loaded_path) = world
                .get::<ScriptInstance>(*e)
                .map(|i| (i.started, i.loaded_path.clone()))
                .unwrap_or_default();
            let started = started && loaded_path == *path;
            {
                let mut g = lock(&host.ctx);
                g.current_script = path.clone();
                g.current_entity = e.to_bits();
            }
            let mut this = Dynamic::from(ScriptEntity { id: e.to_bits() });
            let mut scope = Scope::new();
            // Scripts may read components through this while they run.
            lock(&host.ctx).world = Some(components::WorldPtr(&*world as *const World));
            let mut error = None;
            // Messages sent to this entity last frame.
            if let Some(inbox) = host.inbox.remove(&e.to_bits()) {
                for (name, data, sender) in inbox {
                    let args = (Dynamic::from(ImmutableString::from(name)), data, Dynamic::from(ScriptEntity { id: sender }));
                    call_hook(&mut host, &ast, &mut scope, &mut this, path, "on_message", args, &mut error, &mut hit);
                }
            }
            if !started {
                started_now.push(*e);
                call_hook(&mut host, &ast, &mut scope, &mut this, path, "start", (), &mut error, &mut hit);
            }
            for (f, args) in calls.remove(e).into_iter().flatten() {
                let args: Vec<Dynamic> = args.iter().map(components::json_to_dynamic).collect();
                call_hook(&mut host, &ast, &mut scope, &mut this, path, &f, args, &mut error, &mut hit);
            }
            call_hook(&mut host, &ast, &mut scope, &mut this, path, "update", (dt,), &mut error, &mut hit);
            #[cfg(feature = "physics")]
            for touch in collisions.get(e).into_iter().flatten() {
                let f = match (touch.trigger, touch.ended) {
                    (false, false) => "on_collision",
                    (true, false) => "on_trigger",
                    (false, true) => "on_collision_exit",
                    (true, true) => "on_trigger_exit",
                };
                let other = Dynamic::from(ScriptEntity { id: touch.other.to_bits() });
                call_hook(&mut host, &ast, &mut scope, &mut this, path, f, (other,), &mut error, &mut hit);
            }
            // Its character controller's moves: on_landed / on_left_ground / on_controller_hit.
            #[cfg(feature = "physics")]
            for news in controller_news.get(e).into_iter().flatten() {
                let (f, arg) = news.hook();
                call_hook(&mut host, &ast, &mut scope, &mut this, path, f, (arg,), &mut error, &mut hit);
            }
            // Animation events of its Animator (Unity's AnimationEvent): on_anim_event(name, arg).
            for (name, arg) in anim_events.get(e).into_iter().flatten() {
                let args = (Dynamic::from(ImmutableString::from(name.as_str())), arg.clone());
                call_hook(&mut host, &ast, &mut scope, &mut this, path, "on_anim_event", args, &mut error, &mut hit);
            }
            // Its Animator's root motion (Unity's OnAnimatorMove): world move, turn in Euler degrees.
            if let Some((moved, turned)) = anim_moves.get(e) {
                let args = (Dynamic::from(*moved), Dynamic::from(*turned));
                call_hook(&mut host, &ast, &mut scope, &mut this, path, "on_animator_move", args, &mut error, &mut hit);
            }
            // Its NavMeshAgent's links: on_nav_link_start(link) / on_nav_link_end(link).
            for news in link_news.get(e).into_iter().flatten() {
                let (f, arg) = crate::nav::link_hook(news);
                call_hook(&mut host, &ast, &mut scope, &mut this, path, f, (arg,), &mut error, &mut hit);
            }
            // Its particles: on_particle_collision(other, point) / on_particle_system_stopped().
            for news in particle_news.get(e).into_iter().flatten() {
                let (f, args) = news.hook();
                call_hook(&mut host, &ast, &mut scope, &mut this, path, f, args, &mut error, &mut hit);
            }
            // `after` / `every` calls that are due (also ones set this frame).
            let due = {
                let mut g = lock(&host.ctx);
                let now = g.play_time;
                g.timers.get_mut(&e.to_bits()).map(|t| ScriptTimer::take_due(t, now)).unwrap_or_default()
            };
            for f in due {
                if has_fn(&ast, &f) {
                    call_hook(&mut host, &ast, &mut scope, &mut this, path, &f, (), &mut error, &mut hit);
                } else {
                    let msg = format!("{path}: after / every: this script has no fn {f}()");
                    host.log_error_once(&format!("{path}#timer#{f}"), msg.clone());
                    error = Some(msg);
                }
            }
            if let Some(msg) = error {
                frame_errors.insert(*e, msg);
            }
            frame_costs.insert(*e, timer.elapsed().as_secs_f32() * 1000.0);
        }

        // Apply results.
        let ctx_arc = host.ctx.clone();
        let mut ctx = lock(&ctx_arc);
        ctx.world = None;
        // Messages are delivered next frame (u64::MAX = every scripted entity).
        host.inbox.clear();
        for (target, name, data, sender) in std::mem::take(&mut ctx.messages) {
            if target == u64::MAX {
                for (e, _, _) in &scripted {
                    host.inbox.entry(e.to_bits()).or_default().push((name.clone(), data.clone(), sender));
                }
            } else {
                host.inbox.entry(target).or_default().push((name, data, sender));
            }
        }
        let t_apply = std::time::Instant::now();
        for (e, path, _) in &scripted {
            if let Some(mut inst) = world.get_mut::<ScriptInstance>(*e) {
                if let Some(vars) = ctx.vars.remove(&e.to_bits()) {
                    inst.vars = vars;
                }
                inst.timers = ctx.timers.remove(&e.to_bits()).unwrap_or_default();
                if started_now.contains(e) {
                    inst.started = true;
                    inst.loaded_path = path.clone();
                }
            }
        }
        // Live script state for the Inspector.
        for (e, cost) in frame_costs {
            let avg = host.cost_ms.entry(e).or_insert(cost);
            *avg = *avg * 0.9 + cost * 0.1;
        }
        for (e, _, _) in &scripted {
            match frame_errors.remove(e) {
                Some(msg) => {
                    host.entity_errors.insert(*e, msg);
                }
                None => {
                    host.entity_errors.remove(e);
                }
            }
        }
        if now - host.state_refreshed >= 0.25 || now < host.state_refreshed {
            host.state_refreshed = now;
            for (e, _, _) in &scripted {
                let variables =
                    world.get::<ScriptInstance>(*e).map(|i| format_vars(&i.vars, &ctx.entities)).unwrap_or_default();
                let state = ScriptState {
                    variables,
                    last_error: host.entity_errors.get(e).cloned().unwrap_or_default(),
                    cpu_ms: host.cost_ms.get(e).copied().unwrap_or_default(),
                };
                if let Ok(mut ec) = world.get_entity_mut(*e) {
                    ec.insert(state);
                }
            }
        }
        let mut spawned: HashMap<u64, Entity> = HashMap::new();
        let spawns = std::mem::take(&mut ctx.spawns);
        for req in spawns {
            use editor_runtime::instantiate::{Instantiate, InstantiateSource, instantiate, pool_get};
            let data = ctx.entities.get(&req.pending_id).cloned().unwrap_or_default();
            // `instantiate(..)` and `pool.pool_get(..)`: the code Rust games and the Spawner use.
            let made = match req.pool {
                Some(pool) => match spawned.get(&pool).copied().or_else(|| Entity::try_from_bits(pool)) {
                    Some(pool) => pool_get(world, pool, data.transform),
                    None => Err(format!("pool_get: the pool {pool} is gone")),
                },
                None => Instantiate::parse(&req.kind).and_then(|mut r| {
                    r.transform = data.transform;
                    // A prefab's root keeps its name from the file.
                    r.name = (!matches!(r.source, InstantiateSource::Prefab(_))).then(|| data.name.clone());
                    r.color = Some(data.color.unwrap_or(Color::srgb(0.8, 0.8, 0.8)));
                    instantiate(world, &r)
                }),
            };
            let entity = match made {
                Ok(e) => e,
                Err(err) => {
                    // An empty object, so the script's handle stays valid.
                    warn!(target: "script", "{err}");
                    world.spawn((Name::new(data.name.clone()), data.transform, Visibility::default())).id()
                }
            };
            // The script's view of it as made (a prefab root keeps its own scale, a
            // reused pool object its scale), written back below unchanged.
            if let (Some(t), Some(d)) = (world.get::<Transform>(entity).copied(), ctx.entities.get_mut(&req.pending_id)) {
                d.transform = t;
            }
            spawned.insert(req.pending_id, entity);
        }
        // `e.parent = ..`: after the spawns, so a new instance can go under a
        // canvas (or another new object) in the frame it was made.
        let resolve = |id: u64| spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id));
        for (child, parent) in std::mem::take(&mut ctx.reparents) {
            let Some(child) = resolve(child).filter(|e| world.get_entity(*e).is_ok()) else { continue };
            match parent.map(resolve) {
                None => {
                    world.entity_mut(child).remove::<ChildOf>();
                }
                Some(Some(p)) if world.get_entity(p).is_ok() => {
                    // (The script checked for loops in its snapshot; the world can differ.)
                    let mut ancestors = std::iter::successors(Some(p), |a| world.get::<ChildOf>(*a).map(|c| c.parent()));
                    if ancestors.any(|a| a == child) {
                        warn!(target: "script", "parent: {child} can't go under its own descendant {p}");
                    } else {
                        world.entity_mut(child).insert(ChildOf(p));
                    }
                }
                Some(_) => {}
            }
        }
        // Only what a script changed (most of the snapshot is untouched).
        // (The snapshot is kept for the next frame, so the flags are reset.)
        for (id, data) in
            ctx.entities.iter_mut().filter(|(_, d)| d.dirty_transform || d.dirty_color || d.dirty_visible || d.dirty_tag)
        {
            let (transform, color, visible, tag) = (data.dirty_transform, data.dirty_color, data.dirty_visible, data.dirty_tag);
            (data.dirty_transform, data.dirty_color, data.dirty_visible, data.dirty_tag) = (false, false, false, false);
            let entity = match spawned.get(id) {
                Some(e) => *e,
                None => match Entity::try_from_bits(*id) {
                    Some(e) => e,
                    None => continue,
                },
            };
            let Ok(mut ec) = world.get_entity_mut(entity) else { continue };
            if transform && let Some(mut t) = ec.get_mut::<Transform>() {
                *t = data.transform;
            }
            if color && let (Some(c), Some(mut m)) = (data.color, ec.get_mut::<MaterialSpec>()) {
                m.base_color = c;
            }
            if visible
                && let Some(mut v) = ec.get_mut::<Visibility>()
            {
                *v = if data.visible { Visibility::Inherited } else { Visibility::Hidden };
            }
            if tag {
                if data.tag.is_empty() || data.tag == editor_runtime::UNTAGGED {
                    ec.remove::<editor_runtime::Tag>();
                } else {
                    ec.insert(editor_runtime::Tag(data.tag.clone()));
                }
            }
        }
        #[cfg(feature = "physics")]
        physics::apply(world, &mut ctx, &spawned);
        let ops: Vec<(Entity, components::ComponentOp, String)> = std::mem::take(&mut ctx.component_ops)
            .into_iter()
            .filter_map(|(id, mut op, at)| {
                if let components::ComponentOp::Set { patch, .. } = &mut op {
                    components::remap_event_entities(patch, &spawned);
                }
                spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id)).map(|e| (e, op, at))
            })
            .collect();
        let destroy = std::mem::take(&mut ctx.destroy);
        let events = std::mem::take(&mut ctx.events);
        let scene_request = ctx.scene_request.take();
        let quit = std::mem::take(&mut ctx.quit);
        let cursor_lock = ctx.cursor_lock.take();
        let fullscreen_request = ctx.fullscreen_request.take();
        let player_requests = std::mem::take(&mut ctx.player.requests);
        let anim_requests = std::mem::take(&mut ctx.anim.requests);
        let clip_requests = std::mem::take(&mut ctx.anim.clip_requests);
        let spline_requests = std::mem::take(&mut ctx.spline.requests);
        let nav_requests = std::mem::take(&mut ctx.nav.requests);
        let ik_requests = std::mem::take(&mut ctx.ik.requests);
        let effect_requests = std::mem::take(&mut ctx.effects.requests);
        let particle_requests = std::mem::take(&mut ctx.particles.requests);
        let promesh_edits = std::mem::take(&mut ctx.promesh.meshes);
        let mixer_requests = std::mem::take(&mut ctx.mixer.requests);
        drop(ctx);
        crate::player::apply(world, player_requests);
        crate::mixer::apply(world, mixer_requests);
        crate::animator::apply(world, anim_requests, &spawned);
        crate::animator::apply_clip_requests(world, clip_requests, &spawned);
        crate::spline::apply(world, spline_requests, &spawned);
        crate::nav::apply(world, nav_requests, &spawned);
        crate::ik::apply(world, ik_requests, &spawned);
        crate::effects::apply(world, effect_requests, &spawned);
        crate::particles::apply(world, particle_requests, &spawned);
        crate::promesh::apply(world, promesh_edits, &spawned);
        // `lock_cursor(..)`: in the editor the lock only holds while the game
        // has the Game view focus (see the editor's free_cursor_without_game_focus).
        if let Some(on) = cursor_lock {
            use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
            let mut q = world.query_filtered::<&mut CursorOptions, With<PrimaryWindow>>();
            for mut c in q.iter_mut(world) {
                c.grab_mode = if on { CursorGrabMode::Locked } else { CursorGrabMode::None };
                c.visible = !on;
            }
        }
        // `set_fullscreen(..)`: the player's window; in the editor the Game
        // view is the game's window and is maximized instead (game_screen).
        if let Some(on) = fullscreen_request {
            use bevy::window::{MonitorSelection, PrimaryWindow, WindowMode};
            let mut q = world.query_filtered::<&mut Window, With<PrimaryWindow>>();
            for mut w in q.iter_mut(world) {
                w.mode = if on { WindowMode::BorderlessFullscreen(MonitorSelection::Current) } else { WindowMode::Windowed };
            }
        }
        if quit {
            // The player exits; the editor turns it into Stop.
            world.write_message(AppExit::Success);
        }
        components::apply_ops(world, ops);
        if let Some(trace) = hit {
            let at = trace.steps.first().map_or(0, |s| s.line);
            info!(target: "script", "breakpoint: {}:{at} in {}() on {} (game paused)", trace.script, trace.call, trace.entity_name);
            world.resource_mut::<ScriptDebugSession>().start(trace);
            world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Paused);
        }
        for (sender, name, mut data) in events {
            components::remap_event_entities(&mut data, &spawned);
            if let Some(entity) = Entity::try_from_bits(sender) {
                world.write_message(ScriptEvent { entity, name, data });
            }
        }
        if let Some(path) = scene_request
            && let Some(mut switch) = world.get_resource_mut::<SceneSwitch>()
        {
            switch.request(&path);
        }
        for id in destroy {
            let entity = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id));
            if let Some(e) = entity
                && let Ok(ec) = world.get_entity_mut(e)
            {
                ec.despawn();
            }
        }
        let ms = |a: std::time::Instant, b: std::time::Instant| (b - a).as_secs_f32() * 1000.0;
        let end = std::time::Instant::now();
        world.get_resource_or_insert_with(ScriptFrameTimes::default).record(
            ms(t_snapshot, t_run),
            ms(t_run, t_apply),
            ms(t_apply, end),
            snapshot_entities,
            scripted.len(),
        );
    });
}

pub(super) fn reset_scripts(
    mut commands: Commands,
    q: Query<Entity, Or<(With<ScriptInstance>, With<ScriptState>)>>,
    mut host: ResMut<ScriptHost>,
) {
    for e in &q {
        commands.entity(e).remove::<(ScriptInstance, ScriptState)>();
    }
    host.errors_logged.clear();
    host.cost_ms.clear();
    host.entity_errors.clear();
    host.state_refreshed = f64::NEG_INFINITY;
    host.inbox.clear();
    host.play_start = None;
    host.snapshot_stale = true;
    let mut ctx = lock(&host.ctx);
    ctx.globals.clear();
    ctx.entities.clear();
}

/// The entity below `root` that `path` names: a name finds the first
/// descendant with it (breadth first, nearest first), "Arm/Hand" follows
/// child names step by step (Unity's `transform.Find`).
pub(super) fn find_below(entities: &HashMap<u64, EntityData>, root: u64, path: &str) -> Option<u64> {
    let children = |id: u64| entities.get(&id).map(|d| d.children.as_slice()).unwrap_or_default();
    let named = |id: &u64, name: &str| entities.get(id).is_some_and(|d| d.name == name);
    if path.contains('/') {
        let mut cur = root;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            cur = *children(cur).iter().find(|c| named(c, part))?;
        }
        return Some(cur);
    }
    let mut queue: std::collections::VecDeque<u64> = children(root).iter().copied().collect();
    while let Some(id) = queue.pop_front() {
        if named(&id, path) {
            return Some(id);
        }
        queue.extend(children(id).iter().copied());
    }
    None
}

/// `name = value` lines for the Inspector (sorted by name).
pub(super) fn format_vars(vars: &Map, entities: &HashMap<u64, EntityData>) -> String {
    let mut lines: Vec<String> = vars.iter().map(|(k, v)| format!("{k} = {}", format_value(v, entities))).collect();
    lines.sort();
    lines.join("\n")
}

pub(super) fn format_value(v: &Dynamic, entities: &HashMap<u64, EntityData>) -> String {
    if let Some(v) = v.clone().try_cast::<Vec3>() {
        return format!("vec3({:.2}, {:.2}, {:.2})", v.x, v.y, v.z);
    }
    if let Some(e) = v.clone().try_cast::<ScriptEntity>() {
        return match entities.get(&e.id) {
            Some(d) => format!("entity \"{}\"", d.name),
            None => "entity (gone)".into(),
        };
    }
    if let Ok(f) = v.as_float() {
        return format!("{f:.3}");
    }
    let mut s = v.to_string();
    if s.chars().count() > 80 {
        s = s.chars().take(77).collect::<String>() + "...";
    }
    s
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    /// The scripts' snapshot is kept between frames: what other code moves,
    /// renames or despawns in between must still reach the scripts.
    #[test]
    fn kept_snapshot_sees_changes_made_between_frames() {
        let root = std::env::temp_dir().join("editor_scripting_snapshot_test");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("watch.rhai"),
            "fn update(dt) {
                let t = find(\"Target\");
                if t == () { t = find(\"Moved\"); }
                let gone = if find(\"Gone\") == () { 1.0 } else { 0.0 };
                let renamed = if find(\"Moved\") != () { 1.0 } else { 0.0 };
                this.position = vec3(t.position.x, gone, renamed);
            }",
        )
        .unwrap();
        let mut world = World::new();
        world.insert_resource(ScriptRoot(root));
        world.insert_resource(Time::<()>::default());
        world.insert_resource(ScriptHost::new());
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<ButtonInput<MouseButton>>();
        #[cfg(feature = "physics")]
        world.init_resource::<crate::physics::CollisionCursor>();
        world.init_resource::<crate::physics::ControllerCursor>();
        let target = world.spawn((Name::new("Target"), Transform::from_xyz(1.0, 0.0, 0.0))).id();
        let gone = world.spawn((Name::new("Gone"), Transform::default())).id();
        let me = world.spawn((Name::new("Watcher"), Transform::default(), Script { path: "watch.rhai".into(), ..default() })).id();
        let mut frame = Schedule::default();
        frame.add_systems(run_scripts);
        let mut step = |world: &mut World| {
            frame.run(world);
            world.clear_trackers();
            world.get::<Transform>(me).unwrap().translation
        };
        assert_eq!(step(&mut world), Vec3::new(1.0, 0.0, 0.0), "first frame: the whole snapshot");
        world.get_mut::<Transform>(target).unwrap().translation.x = 2.0;
        world.despawn(gone);
        assert_eq!(step(&mut world), Vec3::new(2.0, 1.0, 0.0), "moved and despawned since the last frame");
        world.get_mut::<Name>(target).unwrap().set("Moved");
        assert_eq!(step(&mut world), Vec3::new(2.0, 1.0, 1.0), "renamed since the last frame");
    }
}
