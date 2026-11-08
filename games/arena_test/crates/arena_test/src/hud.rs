//! The HUD: the scene's `HudBar` / `HudText` / `HudImage` objects (the engine's HUD components)
//! marked with a `HudSlot` show the player's HP, SP, ammo, charge, score, messages, the bot's
//! HP over its head and the crosshair's hit marker. (The source's own HUD is not ported: it
//! drew the original game's interface.)

use bevy::prelude::*;
use editor_gameplay::{HudBar, HudImage, HudText};

use crate::actor::{rules_or, Actor, St, UNLIMITED};
use crate::combat::PlayerHitSomeone;
use crate::rules::{ArenaRules, BotBrain, HudKind, HudSlot, PlayerControlled, WeaponKind};

/// Seconds the crosshair stays red after the player hits someone.
const MARKER_TIME: f32 = 0.15;

/// The hit marker's time left (set by a `PlayerHitSomeone`, runs out by itself).
#[derive(Resource, Default, Clone, Debug)]
pub struct HitMarker {
    pub t: f32,
}

/// The message line for the player's state.
pub fn message(a: &Actor, respawn_delay: f32) -> String {
    match a.st {
        St::Dead => format!("Down! Back in {:.0}", (respawn_delay - a.dead_t).max(0.0).ceil()),
        St::Reload { .. } => "Reloading...".into(),
        _ if a.protect > 0.0 => "Spawn protection".into(),
        _ => String::new(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn update_hud(
    time: Res<Time>,
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
    players: Query<&Actor, With<PlayerControlled>>,
    bots: Query<&Actor, With<BotBrain>>,
    mut hit_msgs: MessageReader<PlayerHitSomeone>,
    mut marker: ResMut<HitMarker>,
    mut bars: Query<(&HudSlot, &mut HudBar)>,
    mut texts: Query<(&HudSlot, &mut HudText)>,
    mut images: Query<(&HudSlot, &mut HudImage)>,
) {
    let rules = rules_or(&rules_q, &fallback);
    let m = &rules.movement;
    if hit_msgs.read().count() > 0 {
        marker.t = MARKER_TIME;
    } else if marker.t > 0.0 {
        marker.t = (marker.t - time.delta_secs()).max(0.0);
    }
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
    for (slot, mut img) in &mut images {
        if slot.kind != HudKind::Crosshair {
            continue;
        }
        let want = if marker.t > 0.0 { Color::srgb(1.0, 0.2, 0.2) } else { Color::srgba(1.0, 1.0, 1.0, 0.85) };
        if img.color != want {
            img.color = want;
        }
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
}
