//! Picking what has no mesh to click in the Scene view (Ctrl+click): trigger
//! and other colliders, particle emitters. The crates that own them register
//! a ray test ([`VolumePickers`]); the editor runs each and selects the
//! nearest hit. (The editor crate doesn't depend on those crates.)

use bevy::prelude::*;

/// On an editor-only mesh that stands for its parent in the Scene view: a
/// click on it selects the parent (a world-space UI canvas's rectangle).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PickSelectsParent;

/// The nearest object of one kind that `ray` hits, with the distance along it.
pub type VolumePicker = fn(&mut World, Ray3d) -> Option<(Entity, f32)>;

/// The registered ray tests, with a name each (for debugging).
#[derive(Resource, Default, Clone)]
pub struct VolumePickers(pub Vec<(&'static str, VolumePicker)>);

impl VolumePickers {
    /// The nearest hit of all of them.
    pub fn pick(world: &mut World, ray: Ray3d) -> Option<(Entity, f32)> {
        let pickers = world.get_resource::<VolumePickers>()?.0.clone();
        pickers.into_iter().filter_map(|(_, f)| f(world, ray)).min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

pub trait VolumePickerAppExt {
    /// Make `picker`'s objects Ctrl+clickable in the Scene view.
    fn add_volume_picker(&mut self, name: &'static str, picker: VolumePicker) -> &mut Self;
}

impl VolumePickerAppExt for App {
    fn add_volume_picker(&mut self, name: &'static str, picker: VolumePicker) -> &mut Self {
        self.init_resource::<VolumePickers>();
        self.world_mut().resource_mut::<VolumePickers>().0.push((name, picker));
        self
    }
}

/// Where `ray` meets the sphere's surface: going in from outside, or out
/// from inside (so a ball around the camera doesn't hide what is in front).
pub fn ray_sphere(ray: Ray3d, center: Vec3, radius: f32) -> Option<f32> {
    let oc = ray.origin - center;
    let b = oc.dot(*ray.direction);
    let c = oc.length_squared() - radius * radius;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    let s = disc.sqrt();
    let (near, far) = (-b - s, -b + s);
    if near >= 0.0 {
        Some(near)
    } else if far >= 0.0 {
        Some(far)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_meets_a_sphere_in_front_not_behind() {
        let ray = Ray3d::new(Vec3::ZERO, Dir3::X);
        assert_eq!(ray_sphere(ray, Vec3::new(5.0, 0.0, 0.0), 1.0), Some(4.0));
        assert_eq!(ray_sphere(ray, Vec3::new(-5.0, 0.0, 0.0), 1.0), None);
        assert_eq!(ray_sphere(ray, Vec3::new(5.0, 3.0, 0.0), 1.0), None);
        // From inside: where it leaves.
        assert_eq!(ray_sphere(ray, Vec3::ZERO, 2.0), Some(2.0));
    }

    #[test]
    fn the_nearest_registered_hit_wins() {
        let mut app = App::new();
        app.add_volume_picker("far", |_, _| Some((Entity::from_raw_u32(1).unwrap(), 9.0)))
            .add_volume_picker("none", |_, _| None)
            .add_volume_picker("near", |_, _| Some((Entity::from_raw_u32(2).unwrap(), 3.0)));
        let hit = VolumePickers::pick(app.world_mut(), Ray3d::new(Vec3::ZERO, Dir3::Z));
        assert_eq!(hit, Some((Entity::from_raw_u32(2).unwrap(), 3.0)));
    }
}
