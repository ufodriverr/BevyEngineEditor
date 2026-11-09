//! Tracers and hit sparks, from two object pools (the engine's `ObjectPool`, Unity's
//! `ObjectPool<T>`): a tracer is a `LineRenderer` from the muzzle to where the shot ended, a spark
//! a small glowing sphere. Both carry a `Lifetime`, which gives a pooled object back to its pool
//! when it runs out, so no entity or material is made per shot once the pools are warm. The source
//! played the original game's effect sequences here; none of them are used.

use bevy::ecs::message::MessageCursor;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use editor_gameplay::Lifetime;
use editor_runtime::effects::{LineColor, LineRenderer, LineWidth};
use editor_runtime::instantiate::{ObjectPool, PoolFactory, pool_get, pool_prewarm};
use editor_runtime::{MaterialSpec, MeshPrimitive};

use crate::combat::Fx;

/// How long a tracer and a spark show (seconds).
const TRACER_SECONDS: f32 = 0.05;
const SPARK_SECONDS: f32 = 0.12;
/// A tracer's width (world units).
const TRACER_WIDTH: f32 = 0.025;
/// Objects each pool makes when it is created, and keeps at most.
const POOL_PREWARM: u32 = 16;
const POOL_MAX: u32 = 64;
/// Brightness of tracers and sparks (above 1 glows with bloom).
const GLOW: f32 = 2.0;

/// The two effect pools of this play session. Made when the first effect is drawn; the editor's
/// Stop removes the resource and the pools with the rest of the play session.
#[derive(Resource, Clone, Copy, Debug)]
pub struct FxPools {
    pub tracers: Entity,
    pub sparks: Entity,
}

/// A colour made brighter for bloom (alpha kept).
pub fn glow_color(color: Color) -> Color {
    let c = color.to_linear();
    Color::linear_rgba(c.red * GLOW, c.green * GLOW, c.blue * GLOW, c.alpha)
}

fn glow(color: Color) -> MaterialSpec {
    MaterialSpec { base_color: color, emissive: color, emissive_strength: GLOW, unlit: true, ..default() }
}

fn spark_look(crit: bool, body: bool) -> (f32, Color) {
    let color = match (body, crit) {
        (true, true) => Color::srgb(1.0, 0.15, 0.1),
        (true, false) => Color::srgb(1.0, 0.75, 0.2),
        (false, _) => Color::srgb(0.8, 0.8, 0.8),
    };
    (if crit { 0.12 } else { 0.07 }, color)
}

/// A new tracer for the pool (its points and colour are set when it is taken).
fn make_tracer(world: &mut World, e: Entity) {
    world.entity_mut(e).insert((
        Name::new("Tracer"),
        LineRenderer {
            points: vec![Vec3::ZERO, Vec3::ZERO],
            use_world_space: true,
            width: LineWidth::constant(TRACER_WIDTH),
            color: LineColor::constant(Color::WHITE),
            ..default()
        },
        Lifetime { seconds: TRACER_SECONDS },
    ));
}

/// A new spark for the pool (its size and colour are set when it is taken).
fn make_spark(world: &mut World, e: Entity) {
    let (radius, color) = spark_look(false, false);
    world.entity_mut(e).insert((Name::new("Spark"), MeshPrimitive::Sphere { radius }, glow(color), NotShadowCaster, Lifetime { seconds: SPARK_SECONDS }));
}

fn make_pools(world: &mut World) -> FxPools {
    let pool = |prewarm| ObjectPool { prefab: String::new(), prewarm, max_size: POOL_MAX };
    let tracers = world.spawn((Name::new("Tracer Pool"), pool(POOL_PREWARM), PoolFactory::new(make_tracer))).id();
    let sparks = world.spawn((Name::new("Spark Pool"), pool(POOL_PREWARM), PoolFactory::new(make_spark))).id();
    for p in [tracers, sparks] {
        if let Err(err) = pool_prewarm(world, p) {
            warn!("arena fx: {err}");
        }
    }
    let pools = FxPools { tracers, sparks };
    world.insert_resource(pools);
    pools
}

/// This session's pools: the ones made before, or new ones (at the first effect, or after
/// something removed them).
pub fn fx_pools(world: &mut World) -> FxPools {
    match world.get_resource::<FxPools>().copied() {
        Some(p) if world.get::<ObjectPool>(p.tracers).is_some() && world.get::<ObjectPool>(p.sparks).is_some() => p,
        _ => make_pools(world),
    }
}

/// Draw one effect with an object from its pool.
pub fn draw(world: &mut World, pools: FxPools, fx: &Fx) -> Result<Entity, String> {
    match *fx {
        Fx::Tracer { from, to, color } => {
            let e = pool_get(world, pools.tracers, Transform::IDENTITY)?;
            if let Some(mut line) = world.get_mut::<LineRenderer>(e) {
                line.points.clear();
                line.points.extend_from_slice(&[from, to]);
                line.color = LineColor::constant(glow_color(color));
            }
            Ok(e)
        }
        Fx::Spark { at, crit, body } => {
            let e = pool_get(world, pools.sparks, Transform::from_translation(at))?;
            let (radius, color) = spark_look(crit, body);
            // (Only what differs: an unchanged component is not rebuilt.)
            if let Some(mut shape) = world.get_mut::<MeshPrimitive>(e)
                && *shape != (MeshPrimitive::Sphere { radius })
            {
                *shape = MeshPrimitive::Sphere { radius };
            }
            if let Some(mut spec) = world.get_mut::<MaterialSpec>(e)
                && spec.base_color != color
            {
                *spec = glow(color);
            }
            Ok(e)
        }
    }
}

/// This frame's tracers and sparks. Exclusive: a pool takes or makes its objects at once.
pub fn spawn_fx(world: &mut World, mut cursor: Local<MessageCursor<Fx>>) {
    let fx: Vec<Fx> = match world.get_resource::<Messages<Fx>>() {
        Some(messages) => cursor.read(messages).cloned().collect(),
        None => return,
    };
    if fx.is_empty() {
        return;
    }
    let pools = fx_pools(world);
    for f in &fx {
        if let Err(err) = draw(world, pools, f) {
            warn_once!("arena fx: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_come_from_warm_pools() {
        let mut world = World::new();
        let pools = fx_pools(&mut world);
        assert_eq!(fx_pools(&mut world).tracers, pools.tracers, "made once");
        let made = |world: &mut World| world.query::<&LineRenderer>().iter(world).count();
        assert_eq!(made(&mut world), POOL_PREWARM as usize);

        let to = Vec3::new(0.0, 0.0, -10.0);
        let tracer = draw(&mut world, pools, &Fx::Tracer { from: Vec3::ZERO, to, color: Color::srgb(1.0, 0.0, 0.0) }).unwrap();
        let line = world.get::<LineRenderer>(tracer).unwrap();
        assert_eq!(line.points, vec![Vec3::ZERO, to]);
        assert!(line.use_world_space);
        assert_eq!(world.get::<Visibility>(tracer), Some(&Visibility::Inherited), "taken: shown");
        assert_eq!(made(&mut world), POOL_PREWARM as usize, "reused, not made");

        let spark = draw(&mut world, pools, &Fx::Spark { at: Vec3::Y, crit: true, body: true }).unwrap();
        assert_eq!(world.get::<Transform>(spark).unwrap().translation, Vec3::Y);
        assert_eq!(world.get::<MeshPrimitive>(spark), Some(&MeshPrimitive::Sphere { radius: 0.12 }));
        assert_eq!(world.get::<MaterialSpec>(spark).unwrap().base_color, Color::srgb(1.0, 0.15, 0.1));
        assert!(world.get::<Lifetime>(spark).is_some(), "gives itself back to the pool");
    }

    #[test]
    fn glow_keeps_alpha_and_brightens() {
        let c = glow_color(Color::linear_rgba(0.5, 0.25, 0.0, 0.5)).to_linear();
        assert_eq!((c.red, c.green, c.blue, c.alpha), (1.0, 0.5, 0.0, 0.5));
    }
}
