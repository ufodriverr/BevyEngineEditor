//! The HUD: the scene's `HudBar` / `HudText` objects (the engine's HUD components) marked with a
//! `HudSlot` show the player's HP, SP, ammo, charge, score, messages and the bot's HP over its
//! head; the engine's `HudHitMarker` flashes on the player's hits, `FloatingText` shows the
//! damage numbers and `CameraImpulse` shakes the camera when the player is hit or fires the
//! Rail. (The source's own HUD is not ported: it drew the original game's interface.)

use bevy::prelude::*;
use editor_gameplay::{CameraImpulse, FloatingText, HudBar, HudText, ShowHitMarker};

use crate::actor::{rules_or, Actor, St, UNLIMITED};
use crate::combat::{Hit, PlayerHitSomeone, Shot};
use crate::rules::{ArenaRules, BotBrain, HudKind, HudSlot, PlayerControlled, WeaponKind};

/// The hit marker's colour for a critical (upper-body) hit; plain hits use the marker's own.
const CRIT_MARKER: Color = Color::srgb(1.0, 0.25, 0.2);

/// The message line for the player's state.
pub fn message(a: &Actor, respawn_delay: f32) -> String {
    match a.st {
        St::Dead => format!("Down! Back in {:.0}", (respawn_delay - a.dead_t).max(0.0).ceil()),
        St::Reload { .. } => "Reloading...".into(),
        _ if a.protect > 0.0 => "Spawn protection".into(),
        _ => String::new(),
    }
}

/// How hard the camera shakes when the player takes `damage`: a light knock for chip damage,
/// capped for the big hits.
pub fn hurt_shake(damage: f32) -> f32 {
    (0.3 + damage / 60.0).min(1.4)
}

/// A damage number: the hit's damage at the hit point, larger and orange-red for a crit.
pub fn damage_number(h: &Hit) -> FloatingText {
    let text = FloatingText::new(h.point + Vec3::Y * 0.3, format!("{:.0}", h.damage.max(0.0)));
    if h.crit {
        text.with_color(Color::srgb(1.0, 0.45, 0.15)).with_font_size(32.0)
    } else {
        text.with_color(Color::srgb(1.0, 0.95, 0.8))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn update_hud(
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
    players: Query<&Actor, With<PlayerControlled>>,
    bots: Query<&Actor, With<BotBrain>>,
    mut bars: Query<(&HudSlot, &mut HudBar)>,
    mut texts: Query<(&HudSlot, &mut HudText)>,
) {
    let rules = rules_or(&rules_q, &fallback);
    let m = &rules.movement;
    let Some(a) = players.iter().next() else { return };
    let spec = a.spec(rules);
    let ammo = a.ammo.get(a.weapon).copied().unwrap_or_default();
    for (slot, mut bar) in &mut bars {
        let v = match slot.kind {
            HudKind::PlayerHp => a.hp / m.hp_max.max(1.0),
            HudKind::PlayerSp => a.sp / m.sp_max.max(1.0),
            HudKind::Charge => {
                if spec.is_some_and(|s| s.kind == WeaponKind::Charge) {
                    a.charge
                } else {
                    0.0
                }
            }
            HudKind::BotHp => bots.iter().next().map_or(0.0, |b| b.hp / m.hp_max.max(1.0)),
            _ => continue,
        }
        .clamp(0.0, 1.0);
        if (bar.value - v).abs() > 1e-3 {
            bar.value = v;
        }
    }
    for (slot, mut text) in &mut texts {
        let s = match slot.kind {
            HudKind::Ammo => match spec {
                Some(w) if w.melee() => w.name.clone(),
                Some(w) => {
                    let reserve = if ammo.reserve >= UNLIMITED / 2 { "inf".to_string() } else { ammo.reserve.to_string() };
                    format!("{}  {} / {}", w.name, ammo.mag, reserve)
                }
                None => String::new(),
            },
            HudKind::Score => format!("Kills {}   Deaths {}", a.kills, a.deaths),
            HudKind::Message => message(a, rules.respawn_delay),
            _ => continue,
        };
        if text.text != s {
            text.text = s;
        }
    }
}

/// Hits and shots → the hit marker, damage numbers and camera shake (the engine's HUD and camera
/// impulse messages).
#[allow(clippy::too_many_arguments)]
pub fn hit_feedback(
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
    players: Query<(Entity, &Actor), With<PlayerControlled>>,
    mut player_hits: MessageReader<PlayerHitSomeone>,
    mut hits: MessageReader<Hit>,
    mut shots: MessageReader<Shot>,
    mut marker: MessageWriter<ShowHitMarker>,
    mut numbers: MessageWriter<FloatingText>,
    mut shake: MessageWriter<CameraImpulse>,
) {
    let rules = rules_or(&rules_q, &fallback);
    let player = players.iter().next();
    let player_e = player.map(|(e, _)| e);
    let mut crit = false;
    for h in hits.read() {
        if Some(h.attacker) == player_e && h.target != h.attacker {
            crit |= h.crit;
            numbers.write(damage_number(h));
        }
        if Some(h.target) == player_e {
            shake.write(CameraImpulse::global(hurt_shake(h.damage), 0.25));
        }
    }
    if player_hits.read().count() > 0 {
        marker.write(if crit { ShowHitMarker::all().with_color(CRIT_MARKER) } else { ShowHitMarker::all() });
    }
    // The Rail's shot kicks the camera (one shake per trigger pull, not per ray).
    let rail = player.is_some_and(|(_, a)| a.spec(rules).is_some_and(|w| w.kind == WeaponKind::Charge));
    let fired = shots.read().filter(|s| Some(s.shooter) == player_e).count() > 0;
    if rail && fired {
        shake.write(CameraImpulse::global(0.9, 0.3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_follow_the_state() {
        let rules = ArenaRules::default();
        let mut a = Actor::new(&rules, &crate::rules::Fighter::default(), Transform::IDENTITY);
        assert_eq!(message(&a, 3.0), "");
        a.protect = 1.0;
        assert_eq!(message(&a, 3.0), "Spawn protection");
        a.set(St::Dead);
        a.dead_t = 0.5;
        assert_eq!(message(&a, 3.0), "Down! Back in 3");
        a.dead_t = 2.2;
        assert_eq!(message(&a, 3.0), "Down! Back in 1");
    }

    #[test]
    fn harder_hits_shake_more_up_to_a_cap() {
        assert!(hurt_shake(10.0) < hurt_shake(40.0));
        assert_eq!(hurt_shake(1000.0), 1.4);
        assert!(hurt_shake(0.0) > 0.0);
    }
}
