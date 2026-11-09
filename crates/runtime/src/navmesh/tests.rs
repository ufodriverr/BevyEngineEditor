//! Bakes of small scenes and the queries on them.

use bevy::math::{Vec2, Vec3};

use super::bake::{NavMeshInput, bake};
use super::carve::{NavObstacleOutline, carve};
use super::query::{NavFilter, area2};
use super::{AREA_JUMP, NavAreaDef, NavLinkMotion, NavMeshBuildSettings, NavMeshData, NavigationSettings, OffMeshLink};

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

/// Every polygon is convex (seen from above, counter-clockwise) with 3..=6 corners.
fn assert_convex(data: &NavMeshData) {
    for (pi, p) in data.polygons.iter().enumerate() {
        let pts = data.points(pi);
        let n = pts.len();
        assert!((3..=6).contains(&n), "polygon {pi} has {n} corners");
        for k in 0..n {
            let a = area2(pts[(k + n - 1) % n], pts[k], pts[(k + 1) % n]);
            assert!(a <= 1e-3, "polygon {pi} is not convex at corner {k}: {pts:?}");
        }
        assert!(!p.links.is_empty() || data.polygons.len() == 1, "polygon {pi} has no neighbour");
    }
}

#[test]
fn a_flat_floor_is_one_region_shrunk_by_the_agent_radius() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 5.0, 0.0);
    let (data, stats) = bake(&input, &NavMeshBuildSettings::default()).unwrap();
    assert_eq!(data.region_count(), 1);
    assert_eq!(stats.regions, 1);
    assert_eq!(data.polygons.len(), 1, "an open square is one polygon");
    // 10 x 10 minus a radius (0.5) all round is 81 m²; the cell size rounds it.
    let area = data.area();
    assert!((area - 81.0).abs() / 81.0 < 0.15, "walkable area {area}");
    assert!(data.bounds_min.x > -4.75 && data.bounds_max.x < 4.75, "{:?} {:?}", data.bounds_min, data.bounds_max);
    assert!(data.bounds_min.x < -4.0 && data.bounds_max.x > 4.0, "{:?} {:?}", data.bounds_min, data.bounds_max);
    assert!(data.vertices.iter().all(|p| p.y.abs() < 0.01), "the mesh lies on the floor");
    assert!(data.is_on_mesh(v(0.0, 0.0, 0.0)) && data.is_on_mesh(v(3.9, 0.2, -3.9)));
    assert!(!data.is_on_mesh(v(4.9, 0.0, 0.0)), "the border the radius keeps free");
    assert!(!data.is_on_mesh(v(0.0, 3.0, 0.0)), "far above");
    assert_eq!(data.version, super::NAVMESH_VERSION);
}

#[test]
fn open_ground_is_a_few_big_polygons_not_strips() {
    // 40 x 40 m, the case that gave 167 strips before.
    let mut input = NavMeshInput::default();
    floor(&mut input, 20.0, 0.0);
    let (data, stats) = bake(&input, &NavMeshBuildSettings::default()).unwrap();
    assert!(data.polygons.len() <= 4, "{} polygons", data.polygons.len());
    assert_convex(&data);
    assert!(stats.milliseconds < 5000.0, "{} ms", stats.milliseconds);
}

#[test]
fn rolling_ground_is_a_few_polygons_with_detail_heights() {
    // 40 x 40 m of gentle hills (at most about 11 degrees), as 2 m quads.
    let h = |x: f32, z: f32| 1.5 * (x / 8.0).sin() * (z / 8.0).cos();
    let mut input = NavMeshInput::default();
    let mut x = -20.0;
    while x < 20.0 {
        let mut z = -20.0;
        while z < 20.0 {
            let (x1, z1) = (x + 2.0, z + 2.0);
            input.add_quad([v(x, h(x, z), z), v(x, h(x, z1), z1), v(x1, h(x1, z1), z1), v(x1, h(x1, z), z)], true);
            z += 2.0;
        }
        x += 2.0;
    }
    let settings = NavMeshBuildSettings { cell_size: 0.25, cell_height: 0.1, ..Default::default() };
    let (data, _) = bake(&input, &settings).unwrap();
    assert!(data.polygons.len() <= 16, "{} polygons", data.polygons.len());
    assert!(data.polygons.iter().any(|p| !p.detail.is_empty()), "the hills need detail heights");
    assert_convex(&data);
    for (px, pz) in [(0.0, 0.0), (12.0, 0.0), (-12.5, 6.0), (6.0, -15.0), (15.0, 15.0)] {
        let truth = h(px, pz);
        let hit = data.nearest_point(v(px, truth + 0.3, pz), data.query_extent()).expect("on the mesh");
        assert!((hit.point.y - truth).abs() < 0.2, "at ({px}, {pz}): mesh {} ground {truth}", hit.point.y);
        assert!(Vec2::new(hit.point.x - px, hit.point.z - pz).length() < 1e-3);
    }
}

#[test]
fn a_square_with_a_hole_is_a_ring_of_convex_polygons() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    // A pillar nobody stands on (a walkable top would be an island of its own).
    input.add_box(v(-2.0, 0.0, -2.0), v(2.0, 1.5, 2.0), false);
    let data = baked(&input);
    assert_eq!(data.region_count(), 1);
    assert!((4..=16).contains(&data.polygons.len()), "{} polygons", data.polygons.len());
    assert_convex(&data);
    for pi in 0..data.polygons.len() {
        let c = data.poly_center(pi);
        assert!(c.x.abs() > 2.4 || c.z.abs() > 2.4, "polygon {pi} sits in the hole: {c}");
    }
    // Round the ring: from one side to the other both ways.
    assert!(data.find_path(v(-6.0, 0.0, 0.0), v(6.0, 0.0, 0.0)).is_some());
    assert!(data.find_path(v(0.0, 0.0, -6.0), v(0.0, 0.0, 6.0)).is_some());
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
            // Its distance from the box: the erosion is by the agent's radius
            // (0.5) round the corners too, as in Recast, less a cell.
            let gap = Vec2::new((p.x.abs() - 2.0).max(0.0), (p.z.abs() - 2.0).max(0.0)).length();
            assert!(gap > 0.4, "{p} is inside the box (or its radius): {path:?}");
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
    // The heights along the way follow the ground: the floor, the ramp, the platform.
    for (x, y) in [(-4.0, 0.0), (-1.0, 0.0), (2.0, 1.0), (8.0, 2.0)] {
        let hit = gentle.nearest_point(v(x, y + 0.2, 0.0), gentle.query_extent()).unwrap();
        assert!((hit.point.y - y).abs() < 0.15, "at x = {x}: {} not {y}", hit.point.y);
    }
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
    // A post off to one side, so the floor is several polygons.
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
fn baked_data_survives_a_round_trip_and_old_files_still_load() {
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
    // A version 1 file (rectangles, no areas, no detail) loads and answers.
    let old = "(version: 1, vertices: [(0.0, 0.0, 0.0), (0.0, 0.0, 4.0), (4.0, 0.0, 4.0), (4.0, 0.0, 0.0)], \
               polygons: [(vertices: [0, 1, 2, 3], links: [], region: 0)])";
    let old = NavMeshData::from_ron(old).unwrap();
    assert!(old.is_outdated() && old.polygons[0].area == 0 && old.polygons[0].detail.is_empty());
    assert_eq!(old.find_path(v(1.0, 0.0, 1.0), v(3.0, 0.0, 3.0)).map(|p| p.len()), Some(2));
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

// ---------------------------------------------------------------------------
// Areas
// ---------------------------------------------------------------------------

/// The project's areas plus "Mud" (index 3) at `cost`.
fn with_mud(cost: f32) -> NavigationSettings {
    let mut s = NavigationSettings::default();
    s.areas.push(NavAreaDef { name: "Mud".into(), cost });
    s
}

#[test]
fn area_costs_send_paths_round_expensive_ground() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    // A strip of mud across the middle, open at the +z end.
    input.add_volume(v(-1.0, -1.0, -11.0), v(1.0, 1.0, 4.0), 3);
    let data = baked(&input);
    assert!(data.polygons.iter().any(|p| p.area == 3), "the strip is mud");
    assert!(data.polygons.iter().any(|p| p.area == 0));
    assert_convex(&data);
    let (from, to) = (v(-6.0, 0.0, 0.0), v(6.0, 0.0, 0.0));
    // Mud as cheap as the rest: straight through.
    let cheap = data.find_path_with(from, to, &[], &with_mud(1.0).filter()).unwrap();
    assert_eq!(cheap.points.len(), 2, "{:?}", cheap.points);
    // Expensive mud: round its end.
    let dear = data.find_path_with(from, to, &[], &with_mud(10.0).filter()).unwrap();
    assert!(dear.points.iter().any(|p| p.z > 4.0), "round the strip: {:?}", dear.points);
    // An agent that never walks on mud: round it too; a goal in it can't be reached.
    let avoid = with_mud(1.0).filter().excluding(1 << 3);
    let round = data.find_path_with(from, to, &[], &avoid).unwrap();
    assert!(round.points.iter().any(|p| p.z > 4.0), "{:?}", round.points);
    let off = data.find_path_with(from, v(0.0, 0.0, -5.0), &[], &avoid).unwrap();
    assert!(off.points.last().unwrap().x.abs() >= 0.9, "it stops at the mud's edge: {:?}", off.points);
    // Settings checks.
    assert!(with_mud(10.0).problems().is_empty());
    assert!(!with_mud(0.5).problems().is_empty(), "costs below 1");
    let mut renamed = NavigationSettings::default();
    renamed.areas[0].name = "Floor".into();
    assert!(!renamed.problems().is_empty(), "the built-in names stay");
    assert_eq!(with_mud(2.0).area_index(" mud "), Some(3));
}

// ---------------------------------------------------------------------------
// Off-mesh links
// ---------------------------------------------------------------------------

/// A floor with a deck 2 m up in the middle (no ramp).
fn deck_scene() -> NavMeshInput {
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    input.add_box(v(-3.0, 0.0, -3.0), v(3.0, 2.0, 3.0), true);
    input
}

#[test]
fn generated_links_drop_off_a_ledge_one_way() {
    let settings = NavMeshBuildSettings { generate_links: true, drop_height: 2.5, jump_distance: 0.0, ..Default::default() };
    let (data, stats) = bake(&deck_scene(), &settings).unwrap();
    assert!(stats.links > 0 && stats.links == data.off_mesh_links.len());
    assert!(data.off_mesh_links.iter().all(|l| l.area == AREA_JUMP && !l.bidirectional && l.start.y > l.end.y + 1.5));
    let (top, ground) = (v(0.0, 2.0, 0.0), v(8.0, 0.0, 0.0));
    let path = data.find_path_with(top, ground, &[], &NavFilter::default()).expect("down off the deck");
    assert_eq!(path.links.len(), 1, "{path:?}");
    let l = path.links[0];
    assert!((path.points[l.index].y - 2.0).abs() < 0.1 && path.points[l.index + 1].y.abs() < 0.1, "{path:?}");
    assert!(path.points[l.index].x > 2.0, "it drops off the side facing the goal: {path:?}");
    // No way back up.
    assert!(data.find_path(ground, top).is_none());
    // Without Generate Links the deck is an island.
    let plain = baked(&deck_scene());
    assert!(plain.off_mesh_links.is_empty() && plain.find_path(top, ground).is_none());
    // A low enough drop goes both ways with a jump-up height.
    let up = NavMeshBuildSettings { jump_up_height: 2.2, ..settings };
    let (both, _) = bake(&deck_scene(), &up).unwrap();
    assert!(both.off_mesh_links.iter().all(|l| l.bidirectional));
    assert!(both.find_path(ground, top).is_some());
}

#[test]
fn generated_links_jump_a_gap_both_ways() {
    let mut input = NavMeshInput::default();
    slab(&mut input, -10.0, -1.0, -5.0, 5.0, 0.0, 0.0);
    slab(&mut input, 1.0, 10.0, -5.0, 5.0, 0.0, 0.0);
    let (a, b) = (v(-6.0, 0.0, 0.0), v(6.0, 0.0, 0.0));
    assert!(baked(&input).find_path(a, b).is_none(), "a 2 m gap");
    let settings = NavMeshBuildSettings { generate_links: true, drop_height: 2.0, jump_distance: 2.5, ..Default::default() };
    let (data, _) = bake(&input, &settings).unwrap();
    let there = data.find_path_with(a, b, &[], &NavFilter::default()).expect("over the gap");
    let back = data.find_path_with(b, a, &[], &NavFilter::default()).expect("and back");
    assert_eq!((there.links.len(), back.links.len()), (1, 1));
    assert!(data.off_mesh_links.iter().all(|l| l.bidirectional));
    // Too wide a gap for the jump distance: no link.
    let short = NavMeshBuildSettings { jump_distance: 1.0, ..settings };
    assert!(bake(&input, &short).unwrap().0.off_mesh_links.is_empty());
}

#[test]
fn placed_links_join_islands_and_their_cost_counts() {
    let mut input = NavMeshInput::default();
    slab(&mut input, -10.0, -1.0, -5.0, 5.0, 0.0, 0.0);
    slab(&mut input, 1.0, 10.0, -5.0, 5.0, 0.0, 0.0);
    let data = baked(&input);
    let template = OffMeshLink { width: 2.0, bidirectional: false, motion: NavLinkMotion::Straight, ..Default::default() };
    let link = super::links::place(&data, v(-1.5, 0.0, 0.0), v(1.5, 0.0, 0.0), 1.0, template).expect("both ends on the mesh");
    assert!(link.start.x < -1.0 && link.end.x > 1.0);
    let filter = NavFilter::default();
    let (a, b) = (v(-6.0, 0.0, 3.0), v(6.0, 0.0, 3.0));
    let path = data.find_path_with(a, b, &[link], &filter).expect("over the placed link");
    assert_eq!(path.links.len(), 1);
    let crossing = path.links[0].link;
    assert!(crossing.start.z > 0.5, "a wide link is crossed near the way: {crossing:?}");
    assert_eq!(path.points[path.links[0].index], crossing.start);
    assert!(data.find_path_with(b, a, &[link], &filter).is_none(), "one way");
    // An area the agent avoids: the link is not used.
    let jump = OffMeshLink { area: 4, ..link };
    assert!(data.find_path_with(a, b, &[jump], &filter.excluding(1 << 4)).is_none());
    // Off the mesh: not placed.
    assert!(super::links::place(&data, v(-30.0, 0.0, 0.0), v(1.5, 0.0, 0.0), 1.0, template).is_none());
}

#[test]
fn links_are_taken_only_when_they_save_enough() {
    // A floor with a block in the middle; a link over the block.
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    input.add_box(v(-3.0, 0.0, -3.0), v(3.0, 1.5, 3.0), true);
    let data = baked(&input);
    let over = OffMeshLink { bidirectional: true, ..Default::default() };
    let link = super::links::place(&data, v(-4.0, 0.0, 0.0), v(4.0, 0.0, 0.0), 1.0, over).expect("both ends on the floor");
    let (a, b) = (v(-6.0, 0.0, 0.0), v(6.0, 0.0, 0.0));
    let filter = NavFilter::default();
    // At a walking cost (1 a meter) the hop over saves the way round.
    let short = data.find_path_with(a, b, &[link], &filter).unwrap();
    assert_eq!(short.links.len(), 1, "{short:?}");
    // At 3 a meter (Cost Modifier) walking round is cheaper.
    let dear = OffMeshLink { cost: Some(3.0), ..link };
    let round = data.find_path_with(a, b, &[dear], &filter).unwrap();
    assert!(round.links.is_empty(), "{round:?}");
    assert!(round.points.len() >= 3);
}

// ---------------------------------------------------------------------------
// Carving
// ---------------------------------------------------------------------------

#[test]
fn carving_cuts_only_the_polygons_an_obstacle_stands_on() {
    let mut input = NavMeshInput::default();
    floor(&mut input, 10.0, 0.0);
    let base = baked(&input);
    let crate_box = NavObstacleOutline {
        points: vec![Vec2::new(-1.0, -1.0), Vec2::new(-1.0, 1.0), Vec2::new(1.0, 1.0), Vec2::new(1.0, -1.0)],
        min_y: 0.0,
        max_y: 1.0,
    }
    .grown(base.settings.agent_radius);
    let carved = carve(&base, std::slice::from_ref(&crate_box));
    assert!(carved.polygons.len() > base.polygons.len());
    assert_convex(&carved);
    assert!(!carved.is_on_mesh(v(0.0, 0.0, 0.0)) && !carved.is_on_mesh(v(1.3, 0.0, 0.0)), "the hole and its radius");
    assert!(carved.is_on_mesh(v(1.7, 0.0, 0.0)));
    let path = carved.find_path(v(-6.0, 0.0, 0.0), v(6.0, 0.0, 0.0)).expect("round the hole");
    assert!(path.len() >= 3, "{path:?}");
    for w in path.windows(2) {
        for i in 0..=40 {
            let p = w[0].lerp(w[1], i as f32 / 40.0);
            assert!(p.x.abs() >= 1.49 || p.z.abs() >= 1.49, "{p} goes through the hole: {path:?}");
        }
    }
    // An obstacle up on a ledge far above, or nowhere near: nothing changes.
    let high = NavObstacleOutline { min_y: 5.0, max_y: 6.0, ..crate_box.clone() };
    assert_eq!(carve(&base, &[high]), base);
    assert_eq!(carve(&base, &[]), base);
}
