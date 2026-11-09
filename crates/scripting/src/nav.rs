//! Navigation for scripts (`editor_runtime::navmesh`, Unity's NavMeshAgent
//! and NavMesh queries):
//!
//! ```rhai
//! this.set_destination(find("Goal").position);   // walk there (needs a NavMeshAgent)
//! if this.has_path && this.remaining_distance < 0.5 { print("there"); }
//! this.nav_stop(); this.nav_resume();
//! let path = nav_path(this.position, target);    // [corners] or ()
//! let p = nav_nearest(point);                    // a point on the mesh or ()
//! if this.is_on_link() { /* jumping */ }
//! fn on_nav_link_start(link) { play("jump"); }  // link.start, link.end, link.jump, link.object
//! fn on_nav_link_end(link) { play("land"); }
//! ```
//!
//! Scripts read a copy of each agent's state (taken before they run) and
//! queue requests, sent as `NavAgentRequest` messages after they ran
//! ([`apply`]); the agent system applies them the same frame. The agents'
//! `NavLinkEvent`s become `on_nav_link_start` / `on_nav_link_end` calls on
//! the agent's own script ([`collect_link_news`]).

use bevy::ecs::message::MessageCursor;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::navmesh::{
    NavAgentCommand, NavAgentRequest, NavAgentState, NavLinkEvent, NavLinkMotion, NavLinkPhase, NavMeshAgent, NavMeshes,
};
use rhai::{Dynamic, Engine, EvalAltResult, Map};

use crate::{ScriptEntity, Shared, err, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("set_destination", "NavMeshAgent: walk to this point along the baked NavMesh (Unity's SetDestination), e.g. this.set_destination(find(\"Goal\").position)."),
    ("nav_stop", "NavMeshAgent: brake and wait where it is (Unity's isStopped = true)."),
    ("nav_resume", "NavMeshAgent: walk on after nav_stop()."),
    ("remaining_distance", "NavMeshAgent: the distance left along its path (0 without one)."),
    ("has_path", "NavMeshAgent: true while it has a path (walking it, crossing a link of it, or arrived at its end)."),
    ("is_on_link", "NavMeshAgent: true while it crosses an off-mesh link (a drop, a jump, a NavMeshLink; Unity's isOnOffMeshLink). Its script also gets on_nav_link_start(link) and on_nav_link_end(link), link = #{start, end, jump, object}."),
    ("nav_path", "A path along the baked NavMesh: an array of corner points from start to end, or () when the end can't be reached."),
    ("nav_nearest", "The nearest point on the baked NavMesh, within 5 units or the given distance (Unity's NavMesh.SamplePosition), or () when there is none."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("set_destination", &["target"]),
    ("nav_path", &["from", "to"]),
    ("nav_nearest", &["point"]),
    ("nav_nearest", &["point", "max_distance"]),
];

/// What an agent looks like to scripts this frame.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AgentView {
    pub remaining_distance: f32,
    pub has_path: bool,
    pub on_link: bool,
}

/// The agents and meshes scripts see this frame, and what they asked for.
#[derive(Default)]
pub(crate) struct NavCtx {
    /// Every object with a NavMeshAgent.
    pub agents: HashMap<u64, AgentView>,
    /// The loaded meshes (shared, not copied).
    pub meshes: NavMeshes,
    /// (object id, request), in call order.
    pub requests: Vec<(u64, NavAgentCommand)>,
}

type R<T> = Result<T, Box<EvalAltResult>>;

fn ask(c: &Shared, id: u64, command: NavAgentCommand) -> R<()> {
    let mut g = lock(c);
    if !g.nav.agents.contains_key(&id) {
        let name = g.entities.get(&id).map_or_else(|| format!("entity {id}"), |d| format!("'{}'", d.name));
        return Err(err(format!("{name} has no NavMeshAgent (add one: Add Component > Navigation > NavMeshAgent)")));
    }
    g.nav.requests.push((id, command));
    Ok(())
}

/// Within `max` of `p`, the nearest point on any mesh.
fn nearest(c: &Shared, p: Vec3, max: f64) -> Dynamic {
    let max = (max as f32).max(0.0);
    let g = lock(c);
    match g.nav.meshes.nearest(p, Vec3::splat(max)) {
        Some((_, hit)) if hit.point.distance(p) <= max => Dynamic::from(hit.point),
        _ => Dynamic::UNIT,
    }
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    let c = ctx.clone();
    engine.register_fn("set_destination", move |e: &mut ScriptEntity, v: Vec3| ask(&c, e.id, NavAgentCommand::SetDestination(v)));
    let c = ctx.clone();
    engine.register_fn("nav_stop", move |e: &mut ScriptEntity| ask(&c, e.id, NavAgentCommand::Stop));
    let c = ctx.clone();
    engine.register_fn("nav_resume", move |e: &mut ScriptEntity| ask(&c, e.id, NavAgentCommand::Resume));
    let c = ctx.clone();
    engine.register_get("remaining_distance", move |e: &mut ScriptEntity| {
        lock(&c).nav.agents.get(&e.id).map_or(0.0, |a| a.remaining_distance as f64)
    });
    let c = ctx.clone();
    engine.register_get("has_path", move |e: &mut ScriptEntity| lock(&c).nav.agents.get(&e.id).is_some_and(|a| a.has_path));
    let c = ctx.clone();
    engine.register_fn("is_on_link", move |e: &mut ScriptEntity| lock(&c).nav.agents.get(&e.id).is_some_and(|a| a.on_link));
    let c = ctx.clone();
    engine.register_fn("nav_path", move |from: Vec3, to: Vec3| match lock(&c).nav.meshes.find_path(from, to) {
        Some(points) => Dynamic::from_array(points.into_iter().map(Dynamic::from).collect()),
        None => Dynamic::UNIT,
    });
    let c = ctx.clone();
    engine.register_fn("nav_nearest", move |p: Vec3| nearest(&c, p, 5.0));
    let c = ctx.clone();
    engine.register_fn("nav_nearest", move |p: Vec3, max: f64| nearest(&c, p, max));
    let c = ctx.clone();
    engine.register_fn("nav_nearest", move |p: Vec3, max: i64| nearest(&c, p, max as f64));
}

/// Before the scripts run: the agents' state and the loaded meshes.
pub(crate) fn snapshot(world: &mut World, n: &mut NavCtx) {
    n.agents.clear();
    n.requests.clear();
    n.meshes = world.get_resource::<NavMeshes>().cloned().unwrap_or_default();
    let mut q = world.query_filtered::<(Entity, Option<&NavAgentState>), (With<NavMeshAgent>, Without<editor_runtime::EditorOnly>)>();
    for (e, s) in q.iter(world) {
        let view = AgentView {
            remaining_distance: s.map_or(0.0, |s| s.remaining_distance),
            has_path: s.is_some_and(|s| s.has_path()),
            on_link: s.is_some_and(|s| s.is_on_link()),
        };
        n.agents.insert(e.to_bits(), view);
    }
}

/// The link messages not yet delivered to scripts.
#[derive(Resource, Default)]
pub(crate) struct NavLinkCursor(MessageCursor<NavLinkEvent>);

/// The agents' link messages since the scripts last ran, per agent.
pub(crate) fn collect_link_news(world: &mut World) -> HashMap<Entity, Vec<NavLinkEvent>> {
    let mut out: HashMap<Entity, Vec<NavLinkEvent>> = HashMap::new();
    if !world.contains_resource::<Messages<NavLinkEvent>>() {
        return out;
    }
    world.init_resource::<NavLinkCursor>();
    world.resource_scope::<NavLinkCursor, _>(|world, mut cursor| {
        let messages = world.resource::<Messages<NavLinkEvent>>();
        for m in cursor.0.read(messages) {
            out.entry(m.entity).or_default().push(*m);
        }
    });
    out
}

/// The script callback for a link message and its argument:
/// `#{start, end, jump, object}` (`object`: the NavMeshLink, or () for a
/// link the bake made).
pub(crate) fn link_hook(news: &NavLinkEvent) -> (&'static str, Dynamic) {
    let mut m = Map::new();
    m.insert("start".into(), Dynamic::from(news.start));
    m.insert("end".into(), Dynamic::from(news.end));
    m.insert("jump".into(), Dynamic::from(news.motion == NavLinkMotion::Jump));
    m.insert("object".into(), news.link.map_or(Dynamic::UNIT, |l| Dynamic::from(ScriptEntity { id: l.to_bits() })));
    let f = match news.phase {
        NavLinkPhase::Started => "on_nav_link_start",
        NavLinkPhase::Finished => "on_nav_link_end",
    };
    (f, Dynamic::from(m))
}

/// After the scripts ran: their requests, as messages for the agents.
pub(crate) fn apply(world: &mut World, requests: Vec<(u64, NavAgentCommand)>, spawned: &HashMap<u64, Entity>) {
    if requests.is_empty() {
        return;
    }
    // (Worlds without the runtime plugin, such as unit tests, have no queue.)
    let Some(mut queue) = world.get_resource_mut::<Messages<NavAgentRequest>>() else { return };
    for (id, command) in requests {
        let entity = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id));
        if let Some(entity) = entity {
            queue.write(NavAgentRequest { entity, command });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{EntityData, ScriptHost};
    use editor_runtime::navmesh::NavMeshInput;

    #[test]
    fn scripts_steer_agents_and_query_the_mesh() {
        let host = ScriptHost::new();
        let mut input = NavMeshInput::default();
        let (a, b) = (5.0f32, -5.0f32);
        input.add_quad(
            [Vec3::new(b, 0.0, b), Vec3::new(b, 0.0, a), Vec3::new(a, 0.0, a), Vec3::new(a, 0.0, b)],
            true,
        );
        let (data, _) = editor_runtime::navmesh::bake::bake(&input, &Default::default()).unwrap();
        {
            let mut g = lock(&host.ctx);
            g.entities.insert(1, EntityData { name: "Walker".into(), ..default() });
            g.entities.insert(2, EntityData { name: "Rock".into(), ..default() });
            g.current_entity = 1;
            g.nav.agents.insert(1, AgentView { remaining_distance: 2.5, has_path: true, on_link: true });
            g.nav.meshes.insert(Entity::PLACEHOLDER, "x.navmesh".into(), Arc::new(data));
        }
        let mut scope = rhai::Scope::new();
        scope.push("walker", ScriptEntity { id: 1 });
        scope.push("rock", ScriptEntity { id: 2 });
        let eval = |scope: &mut rhai::Scope, code: &str| host.engine.eval_with_scope::<Dynamic>(scope, code).map(|d| d.to_string());
        eval(&mut scope, "walker.set_destination(vec3(3.0, 0.0, 1.0)); walker.nav_stop(); walker.nav_resume();").unwrap();
        assert_eq!(eval(&mut scope, "walker.remaining_distance").unwrap(), "2.5");
        assert_eq!(eval(&mut scope, "walker.has_path").unwrap(), "true");
        assert_eq!(eval(&mut scope, "rock.has_path").unwrap(), "false");
        assert_eq!(eval(&mut scope, "walker.is_on_link()").unwrap(), "true");
        assert_eq!(eval(&mut scope, "rock.is_on_link()").unwrap(), "false");
        let none = eval(&mut scope, "rock.set_destination(vec3(0.0, 0.0, 0.0))").unwrap_err().to_string();
        assert!(none.contains("'Rock' has no NavMeshAgent"), "{none}");
        assert_eq!(eval(&mut scope, "nav_path(vec3(-3.0, 0.0, 0.0), vec3(3.0, 0.0, 0.0)).len()").unwrap(), "2");
        assert_eq!(eval(&mut scope, "type_of(nav_path(vec3(-3.0, 0.0, 0.0), vec3(30.0, 0.0, 0.0)))").unwrap(), "()");
        assert_eq!(eval(&mut scope, "nav_nearest(vec3(1.0, 0.5, 1.0)).y").unwrap(), "0.0");
        assert_eq!(eval(&mut scope, "type_of(nav_nearest(vec3(40.0, 0.0, 0.0)))").unwrap(), "()");
        let g = lock(&host.ctx);
        let sent: Vec<NavAgentCommand> = g.nav.requests.iter().map(|(_, r)| *r).collect();
        assert_eq!(
            sent,
            vec![NavAgentCommand::SetDestination(Vec3::new(3.0, 0.0, 1.0)), NavAgentCommand::Stop, NavAgentCommand::Resume]
        );
    }

    #[test]
    fn link_messages_call_the_agents_link_hooks() {
        let news = NavLinkEvent {
            entity: Entity::from_bits(5),
            phase: NavLinkPhase::Started,
            start: Vec3::new(0.0, 2.0, 0.0),
            end: Vec3::new(1.0, 0.0, 0.0),
            motion: NavLinkMotion::Jump,
            link: None,
        };
        let (f, arg) = link_hook(&news);
        assert_eq!(f, "on_nav_link_start");
        let m = arg.cast::<Map>();
        assert!(m["jump"].as_bool().unwrap());
        assert!(m["object"].is_unit());
        assert_eq!(m["end"].clone().cast::<Vec3>(), Vec3::new(1.0, 0.0, 0.0));
        let done = NavLinkEvent { phase: NavLinkPhase::Finished, link: Some(Entity::from_bits(9)), ..news };
        let (f, arg) = link_hook(&done);
        assert_eq!(f, "on_nav_link_end");
        assert_eq!(arg.cast::<Map>()["object"].clone().cast::<ScriptEntity>().id, Entity::from_bits(9).to_bits());
    }
}
