//! Bakes of small scenes and the queries on them.

use bevy::math::Vec3;

use super::bake::{NavMeshInput, bake};
use super::{NavMeshBuildSettings, NavMeshData};

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

/// A square floor facing up, `half` wide each way from the origin, at height `y`.
fn floor(input: &mut NavMeshInput, half: f32, y: f32) {
    input.add_quad([v(-half, y, -half), v(-half, y, half), v(half, y, half), v(half, y, -half)], true);
}

/// A rectangle facing up from (x0, z0) to (x1, z1), its -x side at `y0`, its +x side at `y1`.
fn slab(input: &mut NavMeshInput, x0: f32, x1: f32, z0: f32, z1: f32, y0: f32, y1: f32) {
    input.add_quad([v(x0, y0, z0), v(x0, y0, z1), v(x1, y1, z1), v(x1, y1, z0)], true);
}

fn baked(input: &NavMeshInput) -> NavMeshData {
    bake(input, &NavMeshBuildSettings::default()).unwrap_or_else(|e| panic!("bake failed: {e}")).0
}

fn length(path: &[Vec3]) -> f32 {
    path.windows(2).map(|w| w[0].distance(w[1])).sum()
}

#[test]
fn a_flat_floor_is_one_region_shrunk_by_the_agent_radius() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 5.0, 0.0);
    let (data, stats) = bake(&input, &NavMeshBuildSettings::default()).unwrap();
    assert_eq!(data.region_count(), 1);
    assert_eq!(stats.regions, 1);
    assert_eq!(data.polygons.len(), 1, "an open square merges into one rectangle");
    // 10 x 10 minus a radius (0.5) all round is 81 m²; the cell size rounds it.
    let area = data.area();
    assert!((area - 81.0).abs() / 81.0 < 0.15, "walkable area {area}");
    assert!(data.bounds_min.x > -4.75 && data.bounds_max.x < 4.75, "{:?} {:?}", data.bounds_min, data.bounds_max);
    assert!(data.bounds_min.x < -4.0 && data.bounds_max.x > 4.0, "{:?} {:?}", data.bounds_min, data.bounds_max);
    assert!(data.vertices.iter().all(|p| p.y.abs() < 0.01), "the mesh lies on the floor");
    assert!(data.is_on_mesh(v(0.0, 0.0, 0.0)) && data.is_on_mesh(v(3.9, 0.2, -3.9)));
    assert!(!data.is_on_mesh(v(4.9, 0.0, 0.0)), "the border the radius keeps free");
    assert!(!data.is_on_mesh(v(0.0, 3.0, 0.0)), "far above");
}

#[test]
fn an_obstacle_makes_a_hole_and_paths_go_around_it() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    input.add_box(v(-2.0, 0.0, -2.0), v(2.0, 1.5, 2.0), true);
    let data = baked(&input);
    assert!(!data.is_on_mesh(v(0.0, 0.0, 0.0)), "no floor inside the box");
    assert!(!data.is_on_mesh(v(-2.2, 0.0, 0.0)), "nor within a radius of it");
    assert!(data.is_on_mesh(v(-6.0, 0.0, 0.0)));
    let (from, to) = (v(-6.0, 0.0, 0.0), v(6.0, 0.0, 0.0));
    let path = data.find_path(from, to).expect("a path around the box");
    assert!(path.len() >= 3, "it bends: {path:?}");
    assert!(path[0].distance(from) < 0.01 && path[path.len() - 1].distance(to) < 0.01, "{path:?}");
    for w in path.windows(2) {
        for i in 0..=50 {
            let p = w[0].lerp(w[1], i as f32 / 50.0);
            assert!(p.x.abs() > 2.4 || p.z.abs() > 2.4, "{p} is inside the box (or its radius): {path:?}");
        }
    }
    assert!(path.iter().all(|p| p.y.abs() < 0.2), "it stays on the floor: {path:?}");
    let len = length(&path);
    assert!(len > 12.5 && len < 16.0, "length {len}: {path:?}");
    // A raycast along the floor stops at the hole.
    let hit = data.raycast(from, to).unwrap();
    assert!(hit.blocked && hit.point.x < -2.4 && hit.point.x > -3.2, "{hit:?}");
    assert!(hit.normal.x < -0.9, "the edge faces the ray: {hit:?}");
    let clear = data.raycast(v(-6.0, 0.0, -6.0), v(6.0, 0.0, -6.0)).unwrap();
    assert!(!clear.blocked && (clear.point.x - 6.0).abs() < 0.01, "{clear:?}");
}

#[test]
fn a_ramp_within_the_max_slope_connects_and_a_steeper_one_does_not() {
    // Floor from x = -8 to the ramp's foot, the ramp up to a platform 2 high from x = 4 to 10.
    let scene = |run: f32| {
        let mut input = NavMeshInput::default();
        slab(&mut input, -8.0, 4.0 - run, -3.0, 3.0, 0.0, 0.0);
        slab(&mut input, 4.0 - run, 4.0, -3.0, 3.0, 0.0, 2.0);
        slab(&mut input, 4.0, 10.0, -3.0, 3.0, 2.0, 2.0);
        input
    };
    let (from, to) = (v(-6.0, 0.0, 0.0), v(7.0, 2.0, 0.0));
    // 2 up over 4: 26.6 degrees.
    let gentle = baked(&scene(4.0));
    let path = gentle.find_path(from, to).expect("up the gentle ramp");
    assert!((path[path.len() - 1].y - 2.0).abs() < 0.1, "{path:?}");
    assert_eq!(gentle.region_count(), 1);
    // 2 up over 1: 63 degrees.
    let steep = baked(&scene(1.0));
    assert!(steep.is_on_mesh(to), "the platform is still there");
    assert!(steep.find_path(from, to).is_none(), "but not reachable");
    assert_eq!(steep.region_count(), 2);
}

#[test]
fn a_step_up_to_the_step_height_connects() {
    let scene = |height: f32| {
        let mut input = NavMeshInput::default();
        floor(&mut input, 10.0, 0.0);
        input.add_box(v(-2.0, 0.0, -2.0), v(2.0, height, 2.0), true);
        baked(&input)
    };
    let from = v(-6.0, 0.0, 0.0);
    // 0.3 is below the default step height (0.4).
    let low = scene(0.3);
    let path = low.find_path(from, v(0.0, 0.3, 0.0)).expect("onto the step");
    assert!((path[path.len() - 1].y - 0.3).abs() < 0.05, "{path:?}");
    // 0.8 is not.
    let high = scene(0.8);
    assert!(high.is_on_mesh(v(0.0, 0.8, 0.0)), "its top is walkable");
    assert!(high.find_path(from, v(0.0, 0.8, 0.0)).is_none(), "but can't be stepped onto");
}

#[test]
fn a_bridge_over_the_ground_makes_two_levels() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    // A deck 3 up, 4 wide, 12 long.
    input.add_box(v(-6.0, 2.9, -2.0), v(6.0, 3.1, 2.0), true);
    let data = baked(&input);
    assert!(data.is_on_mesh(v(0.0, 0.0, 0.0)), "the ground under the bridge (2.9 of room)");
    assert!(data.is_on_mesh(v(0.0, 3.1, 0.0)), "the deck");
    assert!(!data.is_on_mesh(v(0.0, 1.6, 0.0)), "between them");
    let up = data.nearest_point(v(0.0, 3.4, 0.0), data.query_extent()).unwrap();
    let down = data.nearest_point(v(0.0, 0.2, 0.0), data.query_extent()).unwrap();
    assert!((up.point.y - 3.1).abs() < 0.05 && down.point.y.abs() < 0.05, "{up:?} {down:?}");
    assert!(data.polygons.iter().any(|p| data.vertices[p.vertices[0] as usize].y > 3.0));
    // Under the bridge, straight along the ground.
    let path = data.find_path(v(0.0, 0.0, -6.0), v(0.0, 0.0, 6.0)).expect("under the bridge");
    assert_eq!(path.len(), 2, "{path:?}");
    assert!(path.iter().all(|p| p.y.abs() < 0.05), "{path:?}");
    // No way up.
    assert!(data.find_path(v(0.0, 0.0, -6.0), v(0.0, 3.1, 0.0)).is_none());
    assert_eq!(data.region_count(), 2);
}

#[test]
fn paths_on_open_ground_are_straight() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    // A post off to one side, so the floor is several rectangles.
    input.add_box(v(5.5, 0.0, 5.5), v(6.5, 2.5, 6.5), true);
    let data = baked(&input);
    assert!(data.polygons.len() > 1, "{} polygons", data.polygons.len());
    for (from, to) in [(v(-6.0, 0.0, 0.0), v(6.0, 0.0, 2.0)), (v(-7.0, 0.0, -7.0), v(7.0, 0.0, 3.0)), (v(7.0, 0.0, -7.0), v(-7.0, 0.0, 7.0))] {
        let path = data.find_path(from, to).unwrap();
        assert_eq!(path.len(), 2, "{from} -> {to}: {path:?}");
        assert!((length(&path) - from.distance(to)).abs() < 0.01);
    }
    // Past the post: it bends round its corner (the erosion bevels the
    // corner, as Recast's does, so that can be two close bends), and the way
    // is no longer than round the sharp corner at (7, 7): 2 x sqrt(17).
    let around = data.find_path(v(3.0, 0.0, 8.0), v(8.0, 0.0, 3.0)).unwrap();
    assert!((3..=4).contains(&around.len()), "{around:?}");
    assert!(length(&around) <= 2.0 * 17f32.sqrt() + 0.01, "{around:?}");
}

#[test]
fn baked_data_survives_a_round_trip() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    input.add_box(v(-2.0, 0.0, -2.0), v(2.0, 1.5, 2.0), true);
    let data = baked(&input);
    let text = data.to_ron().unwrap();
    let back = NavMeshData::from_ron(&text).unwrap();
    assert_eq!(back, data);
    assert_eq!(back.version, super::NAVMESH_VERSION);
    assert_eq!(back.find_path(v(-6.0, 0.0, 0.0), v(6.0, 0.0, 0.0)), data.find_path(v(-6.0, 0.0, 0.0), v(6.0, 0.0, 0.0)));
    assert!(NavMeshData::from_ron("(version: 1, polygons: [oops])").is_err());
}

#[test]
fn agents_slide_along_edges_instead_of_leaving_the_mesh() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 5.0, 0.0);
    let data = baked(&input);
    let start = data.nearest_point(v(0.0, 0.0, 0.0), data.query_extent()).unwrap();
    // Toward a point beyond the +x border: it stops at the border, keeping its z.
    let moved = data.move_along(start, v(9.0, 0.0, 1.0));
    assert!(moved.point.x < 4.75 && moved.point.x > 4.0, "{moved:?}");
    assert!((moved.point.z - 1.0).abs() < 0.01, "{moved:?}");
}

#[test]
fn a_modifier_can_forbid_walking_on_a_surface() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 5.0, 0.0);
    // The same floor once more but not walkable (a NavMeshModifier's Not Walkable).
    input.add_quad([v(-5.0, 0.0, -5.0), v(-5.0, 0.0, 5.0), v(5.0, 0.0, 5.0), v(5.0, 0.0, -5.0)], false);
    // Merged with a walkable one at the same height, either makes it walkable (Recast's rule);
    // alone it is never walkable.
    let mut only = NavMeshInput::default();
    only.add_quad([v(-5.0, 0.0, -5.0), v(-5.0, 0.0, 5.0), v(5.0, 0.0, 5.0), v(5.0, 0.0, -5.0)], false);
    assert!(bake(&only, &NavMeshBuildSettings::default()).is_err());
    assert!(bake(&input, &NavMeshBuildSettings::default()).is_ok());
}
