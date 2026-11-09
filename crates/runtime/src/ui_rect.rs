//! UI placement data shared by the UI crate (which turns it into Bevy UI
//! nodes) and the editor (the Inspector's Rect Transform card, moving and
//! resizing UI in the Game view): [`RectTransform`] and [`CanvasScale`].

use bevy::prelude::*;

/// Where a UI object sits inside its parent, as Unity's RectTransform:
/// anchors as fractions of the parent's rectangle, a pivot, and pixel
/// offsets (canvas pixels). The object must be inside a UI canvas.
///
/// - Anchors together (min = max): the object has a fixed size
///   (`size_delta`) and sits `anchored_position` pixels from that point of
///   the parent.
/// - Anchors apart: the object stretches with the parent between them;
///   `size_delta` is then added to the anchors' distance (negative = an
///   inset), as in Unity.
///
/// Inside a layout group the group places the object; only its size counts.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct RectTransform {
    /// The lower-left anchor as a fraction of the parent: (0, 0) is its
    /// bottom-left corner, (1, 1) its top-right (y points up, as in Unity).
    pub anchor_min: Vec2,
    /// The upper-right anchor as a fraction of the parent.
    pub anchor_max: Vec2,
    /// The object's own reference point as a fraction of its size: (0.5,
    /// 0.5) is its centre, (0, 1) its top-left corner. Position, rotation
    /// and scale are around it.
    pub pivot: Vec2,
    /// Pixels from the anchors' point to the pivot (x right, y up).
    pub anchored_position: Vec2,
    /// Anchors together: the size in pixels. Anchors apart: added to the
    /// anchors' distance (0 = exactly between them).
    pub size_delta: Vec2,
    /// Degrees counter-clockwise around the pivot.
    pub rotation: f32,
    pub scale: Vec2,
}

impl Default for RectTransform {
    fn default() -> Self {
        Self {
            anchor_min: Vec2::splat(0.5),
            anchor_max: Vec2::splat(0.5),
            pivot: Vec2::splat(0.5),
            anchored_position: Vec2::ZERO,
            size_delta: Vec2::new(100.0, 100.0),
            rotation: 0.0,
            scale: Vec2::ONE,
        }
    }
}

impl RectTransform {
    /// Fills the parent (anchors at its corners, no offsets).
    pub fn stretch() -> Self {
        Self { anchor_min: Vec2::ZERO, anchor_max: Vec2::ONE, size_delta: Vec2::ZERO, ..default() }
    }

    /// A fixed-size rectangle centred on `anchor` (a fraction of the parent).
    pub fn at(anchor: Vec2, size: Vec2) -> Self {
        Self { anchor_min: anchor, anchor_max: anchor, size_delta: size, ..default() }
    }

    /// The lower-left corner relative to the lower-left anchor, in pixels
    /// (Unity's `offsetMin`).
    pub fn offset_min(&self) -> Vec2 {
        self.anchored_position - self.pivot * self.size_delta
    }

    /// The upper-right corner relative to the upper-right anchor (Unity's
    /// `offsetMax`).
    pub fn offset_max(&self) -> Vec2 {
        self.anchored_position + (Vec2::ONE - self.pivot) * self.size_delta
    }

    /// Set both offsets (the corners relative to their anchors), keeping
    /// anchors and pivot.
    pub fn set_offsets(&mut self, min: Vec2, max: Vec2) {
        self.size_delta = max - min;
        self.anchored_position = min + self.pivot * self.size_delta;
    }

    /// Is the axis (0 = x, 1 = y) stretched between two anchors?
    pub fn stretched(&self, axis: usize) -> bool {
        self.anchor_min[axis] != self.anchor_max[axis]
    }

    /// The rectangle in a parent of `parent` size, as corners in pixels
    /// from the parent's lower-left corner, y up.
    pub fn rect_in(&self, parent: Vec2) -> Rect {
        let min = parent * self.anchor_min + self.offset_min();
        let max = parent * self.anchor_max + self.offset_max();
        Rect::from_corners(min, max)
    }

    /// New anchors, the rectangle staying where it is in a parent of
    /// `parent` size (what Unity's Inspector does).
    pub fn set_anchors_keep_rect(&mut self, min: Vec2, max: Vec2, parent: Vec2) {
        let rect = self.rect_in(parent);
        self.anchor_min = min;
        self.anchor_max = max;
        self.set_offsets(rect.min - parent * min, rect.max - parent * max);
    }

    /// A new pivot, the rectangle staying where it is.
    pub fn set_pivot_keep_rect(&mut self, pivot: Vec2) {
        let (min, max) = (self.offset_min(), self.offset_max());
        self.pivot = pivot;
        self.set_offsets(min, max);
    }
}

/// Runtime: logical pixels per canvas pixel for a UI canvas now (from its
/// camera's size and the Canvas Scaler settings). Pixel sizes of the UI
/// objects under it are multiplied by it.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component, Debug)]
pub struct CanvasScale(pub f32);

impl Default for CanvasScale {
    fn default() -> Self {
        Self(1.0)
    }
}

/// Runtime: on a world-space UI canvas (Unity's Canvas ▸ Render Mode World
/// Space), put there by the UI crate. The canvas is drawn into a texture of
/// `size` canvas pixels shown on a rectangle in 3D, centred on the canvas
/// object and facing its +Z (seen by a camera looking along -Z, Bevy's
/// default); `pixels_per_unit` canvas pixels make one world unit. The editor
/// moves it with the transform gizmo and leaves it out of Game view UI
/// editing.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component, Debug)]
pub struct WorldSpaceCanvas {
    pub size: Vec2,
    pub pixels_per_unit: f32,
}

impl WorldSpaceCanvas {
    /// The rectangle's size in world units (before the object's scale).
    pub fn world_size(&self) -> Vec2 {
        self.size / self.pixels_per_unit.max(f32::EPSILON)
    }

    /// A texture pixel (from the canvas's top-left, y down) in the canvas
    /// object's own space (from its centre, y up, units; z = 0).
    pub fn local_point(&self, pixel: Vec2) -> Vec3 {
        let f = pixel / self.size.max(Vec2::ONE);
        let w = self.world_size();
        Vec3::new((f.x - 0.5) * w.x, (0.5 - f.y) * w.y, 0.0)
    }

    /// The texture pixel of a point in the canvas object's own space (the
    /// inverse of [`Self::local_point`]; z is ignored).
    pub fn pixel_of_local(&self, local: Vec3) -> Vec2 {
        let w = self.world_size().max(Vec2::splat(f32::EPSILON));
        Vec2::new((local.x / w.x + 0.5) * self.size.x, (0.5 - local.y / w.y) * self.size.y)
    }

    /// Where a world-space ray meets the canvas placed at `at`: the texture
    /// pixel under it and the distance along the ray. `None` when it misses,
    /// runs along the canvas or reaches it from behind (Unity's Graphic
    /// Raycaster ignores reversed graphics).
    pub fn hit(&self, at: &GlobalTransform, ray: Ray3d) -> Option<(Vec2, f32)> {
        let inverse = at.affine().inverse();
        let origin = inverse.transform_point3(ray.origin);
        let dir = inverse.transform_vector3(*ray.direction);
        // The front faces +Z: a ray from the front travels toward -Z.
        if dir.z.is_nan() || dir.z >= -1e-6 {
            return None;
        }
        let t = -origin.z / dir.z;
        if t.is_nan() || t < 0.0 {
            return None;
        }
        let local = origin + dir * t;
        let pixel = self.pixel_of_local(local);
        let inside = pixel.is_finite() && pixel.x >= 0.0 && pixel.y >= 0.0 && pixel.x <= self.size.x && pixel.y <= self.size.y;
        inside.then(|| (pixel, at.transform_point(local).distance(ray.origin)))
    }
}

/// Runtime: on the camera that draws a world-space canvas into its texture
/// (an editor-only child of the canvas). UI under it is not on the Game
/// view's screen.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldCanvasCamera {
    pub canvas: Entity,
}

/// A way keys and a gamepad move the UI focus (Unity's four navigation
/// directions).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavDirection {
    Up,
    Down,
    Left,
    Right,
}

impl NavDirection {
    pub const ALL: [NavDirection; 4] = [NavDirection::Up, NavDirection::Down, NavDirection::Left, NavDirection::Right];

    pub fn name(self) -> &'static str {
        match self {
            NavDirection::Up => "up",
            NavDirection::Down => "down",
            NavDirection::Left => "left",
            NavDirection::Right => "right",
        }
    }
}

/// Where Navigate moves the focus from a control one way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavArrow {
    pub from: Entity,
    pub to: Entity,
    pub direction: NavDirection,
}

/// Runtime: every selectable UI control's navigation targets, worked out by
/// the UI crate with the same function its keyboard / gamepad navigation
/// uses (kept up to date when a control moves, appears or changes its
/// navigation). The editor draws them as arrows (Unity's Visualize) and
/// `editor.ui_layout` lists them.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct UiNavArrows(pub Vec<NavArrow>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_canvas_pixels_round_trip_and_rays_hit_the_front() {
        let canvas = WorldSpaceCanvas { size: Vec2::new(800.0, 600.0), pixels_per_unit: 100.0 };
        assert_eq!(canvas.world_size(), Vec2::new(8.0, 6.0));
        // The top-left pixel is the rectangle's top-left corner (y up).
        assert_eq!(canvas.local_point(Vec2::ZERO), Vec3::new(-4.0, 3.0, 0.0));
        let p = Vec2::new(200.0, 450.0);
        assert!((canvas.pixel_of_local(canvas.local_point(p)) - p).length() < 1e-3);
        // A canvas 10 units ahead of a camera at the origin looking along -Z.
        let at = GlobalTransform::from(Transform::from_xyz(1.0, 0.0, -10.0));
        let ray = Ray3d::new(Vec3::ZERO, Dir3::NEG_Z);
        let (pixel, distance) = canvas.hit(&at, ray).expect("in front");
        // 1 unit left of the canvas's centre: 100 px left of 400.
        assert!((pixel - Vec2::new(300.0, 300.0)).length() < 1e-3, "{pixel}");
        assert!((distance - 10.0).abs() < 1e-4);
        // Off the side, and from behind.
        assert_eq!(canvas.hit(&at, Ray3d::new(Vec3::new(6.0, 0.0, 0.0), Dir3::NEG_Z)), None);
        assert_eq!(canvas.hit(&at, Ray3d::new(Vec3::new(1.0, 0.0, -20.0), Dir3::Z)), None);
        // Turned and scaled: a canvas turned to face +X, twice as big.
        let turned = GlobalTransform::from(
            Transform::from_xyz(10.0, 0.0, 0.0)
                .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
                .with_scale(Vec3::splat(2.0)),
        );
        let (pixel, _) = canvas.hit(&turned, Ray3d::new(Vec3::new(20.0, 3.0, 0.0), Dir3::NEG_X)).expect("front faces +X");
        // 3 units up on a 12-unit-tall rectangle: a quarter of the height above the middle.
        assert!((pixel - Vec2::new(400.0, 150.0)).length() < 1e-2, "{pixel}");
    }

    fn close(a: Rect, b: Rect) -> bool {
        (a.min - b.min).abs().max_element() < 1e-3 && (a.max - b.max).abs().max_element() < 1e-3
    }

    #[test]
    fn edits_keep_the_rect_where_unity_keeps_it() {
        let parent = Vec2::new(800.0, 600.0);
        let mut r = RectTransform { anchored_position: Vec2::new(20.0, 10.0), size_delta: Vec2::new(100.0, 50.0), ..default() };
        let before = r.rect_in(parent);
        r.set_anchors_keep_rect(Vec2::ZERO, Vec2::new(1.0, 0.0), parent);
        assert!(close(r.rect_in(parent), before), "{:?}", r.rect_in(parent));
        assert!(r.stretched(0) && !r.stretched(1));
        r.set_pivot_keep_rect(Vec2::new(0.0, 1.0));
        assert!(close(r.rect_in(parent), before));
        // Offsets round-trip.
        let (min, max) = (Vec2::new(5.0, -3.0), Vec2::new(-7.0, 9.0));
        r.set_offsets(min, max);
        assert!((r.offset_min() - min).length() < 1e-4 && (r.offset_max() - max).length() < 1e-4);
    }
}
