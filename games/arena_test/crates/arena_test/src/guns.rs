//! Gun maths: ported from the source's `weapons.rs` (`smg_pattern`, `dropoff`, the Revolver's
//! pellet ring) with this game's own numbers. The source's patterns are fixed point lists from
//! the original game's scripts; here the same idea (rounds walk a pattern that grows group by
//! group and restarts after a pause) is generated from one `spread` value per weapon.

use bevy::prelude::*;

/// A pattern restarts after this long without firing (the source's `PATTERN_RESET`).
pub const PATTERN_RESET: f32 = 0.5;

/// The auto-fire pattern: groups of four (centre, lower left, top, lower right), each group a
/// step wider, for 8 groups, then again. `spread` is radians per step. (x right, y up.)
pub fn auto_pattern(i: usize, spread: f32) -> Vec2 {
    let g = ((i / 4) % 8) as f32;
    let r = spread * (1.0 + g * 0.15);
    match i % 4 {
        0 => Vec2::ZERO,
        1 => Vec2::new(-r, -r),
        2 => Vec2::new(0.0, r * 1.4),
        _ => Vec2::new(r, -r),
    }
}

/// A shell's rays: one in the middle and the rest on a ring of radius `spread` (the source's
/// Revolver triangle, generalised to `n` rays).
pub fn pellet_ring(n: u32, spread: f32) -> Vec<Vec2> {
    let n = n.max(1);
    let mut out = vec![Vec2::ZERO];
    let ring = n - 1;
    for k in 0..ring {
        let a = std::f32::consts::TAU * k as f32 / ring as f32 + std::f32::consts::FRAC_PI_2;
        out.push(Vec2::new(a.cos(), a.sin()) * spread);
    }
    out
}

/// Linear damage falloff (the source's `ApplyLinearDamageDropoff`): full up to `near`, then down
/// to `min` of it at `far` and beyond.
pub fn dropoff((near, far, min): (f32, f32, f32), d: f32) -> f32 {
    1.0 - (1.0 - min) * ((d - near) / (far - near)).clamp(0.0, 1.0)
}

/// A direction `aim` turned by the pattern offset `off` (x right, y up, per unit forward).
pub fn offset_dir(aim: Vec3, off: Vec2) -> Vec3 {
    let right = aim.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = right.cross(aim).normalize_or(Vec3::Y);
    (aim + right * off.x + up * off.y).normalize_or(aim)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_starts_centred_and_grows() {
        assert_eq!(auto_pattern(0, 0.01), Vec2::ZERO);
        assert_eq!(auto_pattern(4, 0.01), Vec2::ZERO);
        assert!(auto_pattern(5, 0.01).length() > auto_pattern(1, 0.01).length());
        assert_eq!(auto_pattern(32, 0.01), auto_pattern(0, 0.01), "repeats after 8 groups");
    }

    #[test]
    fn pellets_ring_round_the_middle() {
        let p = pellet_ring(5, 0.05);
        assert_eq!(p.len(), 5);
        assert_eq!(p[0], Vec2::ZERO);
        assert!(p[1..].iter().all(|v| (v.length() - 0.05).abs() < 1e-5));
        assert_eq!(pellet_ring(1, 0.05), vec![Vec2::ZERO]);
    }

    #[test]
    fn falloff_is_linear_between_near_and_far() {
        let f = (20.0, 40.0, 0.3);
        assert_eq!(dropoff(f, 10.0), 1.0);
        assert!((dropoff(f, 30.0) - 0.65).abs() < 1e-5);
        assert!((dropoff(f, 100.0) - 0.3).abs() < 1e-5);
    }

    #[test]
    fn offsets_turn_the_aim() {
        let aim = Vec3::NEG_Z;
        assert!((offset_dir(aim, Vec2::ZERO) - aim).length() < 1e-6);
        let r = offset_dir(aim, Vec2::new(0.1, 0.0));
        assert!(r.x > 0.0, "x offsets to the right of the aim: {r:?}");
        let u = offset_dir(aim, Vec2::new(0.0, 0.1));
        assert!(u.y > 0.0, "y offsets up: {u:?}");
    }
}
