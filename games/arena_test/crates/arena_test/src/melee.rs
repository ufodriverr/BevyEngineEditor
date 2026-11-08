//! The blade's attacks: ported from the source's melee model (`weapons.rs` `MeleeAttack`,
//! `Volume`, `overlaps`, `follow_up`, and the attack state in `game.rs`), cut down to one
//! weapon: a three-step tap combo, a held heavy slash and an air slam. The timings and volumes
//! are this game's own (metres and seconds); the shape of the model is the source's: hits at
//! state times inside volumes in the attacker's space, a lunge, follow-ups queued from the start
//! of a state and taken once it passes the rule's time, and no jump / dodge / move exit.

use bevy::prelude::*;

/// A hit volume in the attacker's space (feet at the origin, forward -Z), metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Volume {
    /// A box from `c` reaching `len` forward, `w` wide and `h` tall (centred on `c` across).
    Box { c: Vec3, w: f32, h: f32, len: f32 },
    /// An upright cylinder of `radius` from `c` up to `c.y + h`.
    Cyl { c: Vec3, radius: f32, h: f32 },
}

/// What a hit does besides its damage (the source's `Cond` + the strong attribute's flinch).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cond {
    None,
    /// Slides the target away from the attacker at `speed` m/s, braking at `decel`, for `secs`.
    Push { secs: f32, speed: f32, decel: f32 },
    /// Knocks the target into the air: `away` m/s horizontally, `up` m/s upward.
    Blow { away: f32, up: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reaction {
    pub cond: Cond,
    /// Seconds the target is held in the flinch state (0: only the hit, no stop).
    pub flinch: f32,
}

impl Reaction {
    pub const NONE: Reaction = Reaction { cond: Cond::None, flinch: 0.0 };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitSpec {
    /// State time of the hit (s).
    pub at: f32,
    pub vol: Volume,
    /// Damage = the weapon's power x this.
    pub factor: f32,
    pub reaction: Reaction,
    /// Waits for the ground (a slam), at most 1.5 s past `at`.
    pub on_land: bool,
}

/// One attack state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeleeAttack {
    pub id: &'static str,
    pub hits: &'static [HitSpec],
    /// End of the active part: follow-ups fire from here at the earliest.
    pub normal: f32,
    /// The whole state.
    pub total: f32,
    /// Forward speed at the start, fading out over the first 60 % of `normal` (m/s).
    pub lunge: f32,
    /// A slam: hang this long in the air, then drop at `drop_speed` m/s (forward `drop_fwd`).
    pub hang: f32,
    pub drop_speed: f32,
    pub drop_fwd: f32,
}

const SLASH_BOX: Volume = Volume::Box { c: Vec3::new(0.0, 0.9, 0.2), w: 1.8, h: 1.8, len: 2.0 };

const SLASH1: &[HitSpec] = &[HitSpec { at: 0.15, vol: SLASH_BOX, factor: 1.0, reaction: Reaction { cond: Cond::None, flinch: 0.25 }, on_land: false }];
const SLASH2: &[HitSpec] = &[HitSpec { at: 0.15, vol: SLASH_BOX, factor: 1.1, reaction: Reaction { cond: Cond::None, flinch: 0.25 }, on_land: false }];
const SLASH3: &[HitSpec] = &[HitSpec {
    at: 0.2,
    vol: SLASH_BOX,
    factor: 1.5,
    reaction: Reaction { cond: Cond::Push { secs: 0.15, speed: 10.0, decel: 60.0 }, flinch: 0.4 },
    on_land: false,
}];
const HEAVY: &[HitSpec] = &[HitSpec {
    at: 0.35,
    vol: Volume::Box { c: Vec3::new(0.0, 0.9, 0.2), w: 2.4, h: 2.0, len: 2.4 },
    factor: 2.5,
    reaction: Reaction { cond: Cond::Blow { away: 8.0, up: 7.0 }, flinch: 0.0 },
    on_land: false,
}];
const SLAM: &[HitSpec] = &[HitSpec {
    at: 0.3,
    vol: Volume::Cyl { c: Vec3::new(0.0, -0.3, 0.0), radius: 2.4, h: 1.6 },
    factor: 2.0,
    reaction: Reaction { cond: Cond::Blow { away: 4.0, up: 6.0 }, flinch: 0.0 },
    on_land: true,
}];

/// The blade's attack by id.
pub fn melee(id: &str) -> Option<MeleeAttack> {
    let base = MeleeAttack { id: "", hits: &[], normal: 0.35, total: 0.6, lunge: 4.0, hang: 0.0, drop_speed: 0.0, drop_fwd: 0.0 };
    Some(match id {
        "slash1" => MeleeAttack { id: "slash1", hits: SLASH1, ..base },
        "slash2" => MeleeAttack { id: "slash2", hits: SLASH2, ..base },
        "slash3" => MeleeAttack { id: "slash3", hits: SLASH3, normal: 0.45, total: 0.8, lunge: 6.0, ..base },
        "heavy" => MeleeAttack { id: "heavy", hits: HEAVY, normal: 0.6, total: 1.0, lunge: 7.0, ..base },
        "jump" => MeleeAttack { id: "jump", hits: SLAM, normal: 0.5, total: 0.9, lunge: 0.0, hang: 0.25, drop_speed: 18.0, drop_fwd: 4.0 },
        _ => return None,
    })
}

/// A left-button press, as the source reads it: a release before the hold time is a tap, the
/// button still down at the hold time is a hold (it fires then, without waiting for the release).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Tap,
    Hold,
}

/// Seconds the button must stay down to be a hold.
pub const HOLD_TIME: f32 = 0.2;

/// The first attack of a press on the ground.
pub fn first_attack(c: Click) -> &'static str {
    match c {
        Click::Tap => "slash1",
        Click::Hold => "heavy",
    }
}

/// The follow-up a press during attack `current` queues, and the state time it fires at.
pub fn follow_up(current: &str, c: Click) -> Option<(&'static str, f32)> {
    Some(match (current, c) {
        ("slash1", Click::Tap) => ("slash2", 0.35),
        ("slash2", Click::Tap) => ("slash3", 0.35),
        ("slash3", Click::Tap) => ("slash1", 0.45),
        ("slash1" | "slash2" | "slash3", Click::Hold) => ("heavy", 0.35),
        ("jump", _) => ("heavy", 0.8),
        _ => return None,
    })
}

/// Does a body (feet at `p` in the attacker's space, `radius` wide, `height` tall) touch the
/// volume? Sampled along the body's axis like the source.
pub fn overlaps(vol: &Volume, p: Vec3, radius: f32, height: f32) -> bool {
    let samples = 6;
    (0..=samples).any(|i| {
        let q = p + Vec3::Y * (radius + (height - 2.0 * radius).max(0.0) * i as f32 / samples as f32);
        match *vol {
            Volume::Box { c, w, h, len } => {
                let d = q - c;
                let fwd = -d.z;
                d.x.abs() <= w * 0.5 + radius && d.y.abs() <= h * 0.5 + radius && fwd >= -radius && fwd <= len + radius
            }
            Volume::Cyl { c, radius: rr, h } => {
                let d = q - c;
                Vec2::new(d.x, d.z).length() <= rr + radius && d.y >= -radius && d.y <= h + radius
            }
        }
    })
}

/// A volume's middle in the attacker's space (where the line-of-sight test starts).
pub fn middle(vol: &Volume) -> Vec3 {
    match *vol {
        Volume::Box { c, len, .. } => c - Vec3::Z * len * 0.5,
        Volume::Cyl { c, h, .. } => c + Vec3::Y * h * 0.5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_reaches_forward_not_back() {
        let v = SLASH_BOX;
        assert!(overlaps(&v, Vec3::new(0.0, 0.0, -1.5), 0.4, 1.8), "a body 1.5 m ahead is hit");
        assert!(!overlaps(&v, Vec3::new(0.0, 0.0, 3.0), 0.4, 1.8), "a body behind is not");
        assert!(!overlaps(&v, Vec3::new(3.0, 0.0, -1.0), 0.4, 1.8), "nor one far to the side");
    }

    #[test]
    fn slam_cylinder_hits_around() {
        let v = SLAM[0].vol;
        for p in [Vec3::new(2.0, 0.0, 0.0), Vec3::new(-1.5, 0.0, 1.5), Vec3::new(0.0, 0.0, -2.5)] {
            assert!(overlaps(&v, p, 0.4, 1.8), "{p:?}");
        }
        assert!(!overlaps(&v, Vec3::new(4.0, 0.0, 0.0), 0.4, 1.8));
    }

    #[test]
    fn combo_chains_and_hold_goes_heavy() {
        assert_eq!(follow_up("slash1", Click::Tap).map(|f| f.0), Some("slash2"));
        assert_eq!(follow_up("slash3", Click::Tap).map(|f| f.0), Some("slash1"));
        assert_eq!(follow_up("slash2", Click::Hold).map(|f| f.0), Some("heavy"));
        assert_eq!(follow_up("heavy", Click::Tap), None);
        for id in ["slash1", "slash2", "slash3", "heavy", "jump"] {
            let m = melee(id).unwrap();
            assert!(m.hits.iter().all(|h| h.at <= m.total), "{id}: hits inside the state");
            assert!(m.normal <= m.total, "{id}");
        }
    }
}
