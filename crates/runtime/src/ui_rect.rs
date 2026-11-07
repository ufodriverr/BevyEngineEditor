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

#[cfg(test)]
mod tests {
    use super::*;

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
