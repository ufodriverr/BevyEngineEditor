//! Arena Test: the base mechanics of a third-person arena shooter, ported into the Bevy Engine
//! Editor to find which tools the engine still lacks (see `GAPS.md` next to the project).
//!
//! The level, the fighters, the camera, the HUD and the tuning are scene objects made of the
//! engine's components (`CharacterController3d`, `ThirdPersonCamera`, `Collider3d`, `HudBar`…)
//! plus this game's own (`Fighter`, `ArenaRules`, `BotBrain`, `CoverPoint`, `HudSlot`…). This
//! crate is the game's code: the fighters' state machine and movement (`actor`), guns
//! (`guns`), the blade (`melee`), hits / damage / respawn (`combat`), the player's controls
//! (`input`), the bot (`bot`), the HUD (`hud`) and tracers / sparks (`fx`).
//!
//! Frame order (`Update`, Play only): spawn the runtime state, read input and think, run the
//! state machines (they hand their velocity to the character controllers), the engine moves the
//! characters and the camera ([`PhysicsSetupSystems::Characters`]), then read the moves back,
//! resolve shots and swings, apply hits, respawn, and show it.

pub mod actor;
pub mod bot;
pub mod combat;
pub mod fx;
pub mod guns;
pub mod hud;
pub mod input;
pub mod melee;
pub mod rules;

use bevy::prelude::*;
use editor_physics::PhysicsSetupSystems;

/// The game's system steps, in order, around the engine's character move.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArenaSystems {
    /// Runtime state for new fighters and bots.
    Spawn,
    /// Input and the bot's decisions → `Intent`.
    Think,
    /// The state machines → the controllers' velocity, shots and swings.
    Act,
    /// After the move: grounded / landings / falls.
    AfterMove,
    /// Hits, damage, kills, respawns.
    Combat,
    /// HUD, poses, effects, the status mirror.
    Present,
}

pub struct ArenaTestPlugin;

impl Plugin for ArenaTestPlugin {
    fn build(&self, app: &mut App) {
        // (reflect_auto_register registers these in the editor's build; the player loads the
        // same scenes, so they are registered here as well)
        app.register_type::<rules::ArenaRules>()
            .register_type::<rules::Fighter>()
            .register_type::<rules::PlayerControlled>()
            .register_type::<rules::BotBrain>()
            .register_type::<rules::CoverPoint>()
            .register_type::<rules::HudSlot>()
            .register_type::<rules::FighterVisual>()
            .register_type::<rules::WeaponModel>()
            .register_type::<rules::FighterStatus>()
            .add_message::<combat::Shot>()
            .add_message::<combat::Swing>()
            .add_message::<combat::Hit>()
            .add_message::<combat::Fx>()
            .add_message::<combat::PlayerHitSomeone>()
            .init_resource::<hud::HitMarker>();

        app.configure_sets(
            Update,
            (ArenaSystems::Spawn, ArenaSystems::Think, ArenaSystems::Act).chain().before(PhysicsSetupSystems::Characters),
        )
        .configure_sets(
            Update,
            (ArenaSystems::AfterMove, ArenaSystems::Combat, ArenaSystems::Present).chain().after(PhysicsSetupSystems::Characters),
        );

        app.add_systems(Update, (actor::init_fighters, bot::init_bots).in_set(ArenaSystems::Spawn))
            .add_systems(Update, (input::player_input, bot::bot_think).in_set(ArenaSystems::Think))
            .add_systems(Update, actor::actor_update.in_set(ArenaSystems::Act))
            .add_systems(Update, actor::after_move.in_set(ArenaSystems::AfterMove))
            .add_systems(
                Update,
                (combat::resolve_shots, combat::resolve_swings, combat::apply_hits, combat::respawn_dead).chain().in_set(ArenaSystems::Combat),
            )
            .add_systems(
                Update,
                (hud::update_hud, actor::present_fighters, actor::write_status, input::aim_zoom, fx::spawn_fx).in_set(ArenaSystems::Present),
            );
    }
}
