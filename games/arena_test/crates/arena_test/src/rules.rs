//! The game's scene components: the data a designer edits in the Inspector and that scenes save.
//!
//! `ArenaTuning` is the port of the source game's `Tempo` (the movement tempo it loads) and its
//! weapon records: the same fields the mechanics read, with this game's own values (no numbers or
//! tables are taken from the original game's data files). It is a data asset
//! (`assets/data/arena_tuning.asset.ron`, Unity's ScriptableObject) that the "Game Rules" object's
//! `ArenaRules` points at, so every level shares one weapon table. Everything else here marks scene
//! objects for the game's systems: who fights (`Fighter`), who is driven by the keyboard
//! (`PlayerControlled`) or the AI (`BotBrain`), where to hide (`CoverPoint`), what each HUD object
//! shows (`HudSlot`) and the model part that shows the pose (`FighterVisual`). Spawn points are
//! plain objects with the engine's `Tag` "Respawn". `FighterStatus` is runtime-only (`LiveState`):
//! the Inspector shows it while playing, Add Component doesn't offer it, scenes don't save it.

use bevy::prelude::*;
use editor_runtime::ReflectLiveState;
use editor_runtime::data_asset::{DataAsset, DataAssetChanged, DataAssetHandles, DataRef};

/// The movement tempo and the weapon table: a data asset file (Assets > Create > Data Asset >
/// ArenaTuning) that every level's "Game Rules" points at.
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct ArenaTuning {
    pub movement: Movement,
    /// The weapons fighters can carry; a `Fighter`'s kit names them.
    pub weapons: Vec<WeaponSpec>,
}

impl Default for ArenaTuning {
    fn default() -> Self {
        Self { movement: Movement::default(), weapons: default_weapons() }
    }
}

fn default_weapons() -> Vec<WeaponSpec> {
    vec![WeaponSpec::rifle(), WeaponSpec::scatter(), WeaponSpec::rail(), WeaponSpec::blade()]
}

/// The match's rules: the tuning file and respawn. One per scene (the "Game Rules" object);
/// without one the defaults below apply.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct ArenaRules {
    /// The movement tempo and weapon table (an `ArenaTuning` data asset); none: the defaults in
    /// code.
    pub tuning: DataRef<ArenaTuning>,
    /// The tuning file's movement, copied in when the file loads or changes (not saved).
    #[reflect(ignore)]
    pub movement: Movement,
    /// The tuning file's weapons (not saved); a `Fighter`'s kit names them.
    #[reflect(ignore)]
    pub weapons: Vec<WeaponSpec>,
    /// Seconds dead before respawning at a "Respawn"-tagged object.
    pub respawn_delay: f32,
    /// Seconds of invulnerability (and no attacks) after a respawn.
    pub spawn_protect: f32,
    /// Falling below this height kills (out of the arena).
    pub kill_height: f32,
}

impl Default for ArenaRules {
    fn default() -> Self {
        Self {
            tuning: DataRef::default(),
            movement: Movement::default(),
            weapons: default_weapons(),
            respawn_delay: 3.0,
            spawn_protect: 2.0,
            kill_height: -20.0,
        }
    }
}

impl ArenaRules {
    pub fn weapon(&self, name: &str) -> Option<&WeaponSpec> {
        self.weapons.iter().find(|w| w.name == name)
    }

    /// Copy the tuning file's values in (asking for the file when nothing has yet). Without a
    /// file: the defaults in code. A file that is still loading changes nothing yet: its values
    /// arrive with `DataAssetChanged`.
    fn retune(&mut self, server: &AssetServer, handles: &mut DataAssetHandles, assets: &Assets<DataAsset>) {
        if self.tuning.is_none() {
            let t = ArenaTuning::default();
            (self.movement, self.weapons) = (t.movement, t.weapons);
            return;
        }
        handles.load(server, &self.tuning.path);
        if let Some(t) = self.tuning.get(handles, assets) {
            (self.movement, self.weapons) = (t.movement.clone(), t.weapons.clone());
        }
    }
}

/// A "Game Rules" object appeared (scene loaded, Add Component, Stop): load its tuning file and
/// take its values. (The copy bypasses change detection: it is derived data, not an edit.)
pub fn on_rules_inserted(
    ev: On<Insert, ArenaRules>,
    mut rules: Query<&mut ArenaRules>,
    server: Res<AssetServer>,
    mut handles: ResMut<DataAssetHandles>,
    assets: Res<Assets<DataAsset>>,
) {
    if let Ok(mut r) = rules.get_mut(ev.entity) {
        r.bypass_change_detection().retune(&server, &mut handles, &assets);
    }
}

/// A tuning file loaded or changed (saved in the Inspector, edited on disk): the rules pointing
/// at it take the new values, also while playing.
pub fn on_tuning_changed(
    ev: On<DataAssetChanged>,
    mut rules: Query<&mut ArenaRules>,
    server: Res<AssetServer>,
    mut handles: ResMut<DataAssetHandles>,
    assets: Res<Assets<DataAsset>>,
) {
    for mut r in &mut rules {
        if r.tuning.is(&ev.path) {
            r.bypass_change_detection().retune(&server, &mut handles, &assets);
        }
    }
}

/// While playing: a "Game Rules" edited in the Inspector (another tuning file picked) retunes.
/// The first run, at Play, sees every one as changed.
pub fn retune_changed_rules(
    mut rules: Query<&mut ArenaRules, Changed<ArenaRules>>,
    server: Res<AssetServer>,
    mut handles: ResMut<DataAssetHandles>,
    assets: Res<Assets<DataAsset>>,
) {
    for mut r in &mut rules {
        r.bypass_change_detection().retune(&server, &mut handles, &assets);
    }
}

/// The movement tempo (the source's `Tempo`): speeds in m/s, times in seconds, costs in SP.
/// Gravity is the `CharacterController3d`'s own `gravity`.
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct Movement {
    pub hp_max: f32,
    pub sp_max: f32,
    /// SP regained per second, as a share of `sp_max` (not while sprinting).
    pub sp_regen: f32,
    /// Fastest fall (m/s, positive).
    pub max_fall: f32,
    /// Run speed on the ground; the direction rates scale it (forward / sideways / backward,
    /// by the angle between the facing and the move: under 22.5 degrees forward, from 157.5 back).
    pub move_speed: f32,
    pub front_rate: f32,
    pub side_rate: f32,
    pub back_rate: f32,
    /// Upward speed of a jump (straight up; the air move steers).
    pub jump_speed: f32,
    /// Air speed as a share of `move_speed` (no direction rates in the air).
    pub air_move_rate: f32,
    /// After a jump's landing: this share of the speed for `land_delay` seconds.
    pub land_move_rate: f32,
    pub land_delay: f32,
    /// Sprint: straight ahead at `move_speed` x this; needs `sprint_required` SP to start and
    /// drains `sprint_drain` every `sprint_drain_period` seconds.
    pub sprint_rate: f32,
    pub sprint_required: f32,
    pub sprint_drain: f32,
    pub sprint_drain_period: f32,
    /// Dodge roll (Jump with only a sideways move held): SP cost, speed for `dodge_time`, then
    /// braking at `dodge_decel` for `dodge_delay`.
    pub dodge_required: f32,
    pub dodge_speed: f32,
    pub dodge_time: f32,
    pub dodge_decel: f32,
    pub dodge_delay: f32,
    /// Wall jump (Jump against a wall during a jump that started while moving): SP cost, launch
    /// speed, cling time before the kick, rise time (no steering), landing stop.
    pub walljump_required: f32,
    pub walljump_force: f32,
    pub walljump_cling: f32,
    pub walljump_rise: f32,
    pub walljump_landing: f32,
    /// How far ahead of the body a wall still counts for a wall jump (m).
    pub wall_reach: f32,
    /// Feel aids of the source port: Jump is remembered this long when the state can't take it
    /// yet; Jump still works this long after walking off a ledge.
    pub jump_buffer: f32,
    pub coyote_time: f32,
}

impl Default for Movement {
    fn default() -> Self {
        Self {
            hp_max: 100.0,
            sp_max: 100.0,
            sp_regen: 0.3,
            max_fall: 40.0,
            move_speed: 6.5,
            front_rate: 1.0,
            side_rate: 0.9,
            back_rate: 0.75,
            jump_speed: 8.5,
            air_move_rate: 0.9,
            land_move_rate: 0.5,
            land_delay: 0.15,
            sprint_rate: 1.6,
            sprint_required: 20.0,
            sprint_drain: 8.0,
            sprint_drain_period: 0.5,
            dodge_required: 15.0,
            dodge_speed: 13.0,
            dodge_time: 0.25,
            dodge_decel: 45.0,
            dodge_delay: 0.2,
            walljump_required: 20.0,
            walljump_force: 10.0,
            walljump_cling: 0.2,
            walljump_rise: 0.35,
            walljump_landing: 0.15,
            wall_reach: 0.35,
            jump_buffer: 0.15,
            coyote_time: 0.1,
        }
    }
}

/// How a weapon fires.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum WeaponKind {
    /// Fires while Fire is held, one ray per round along a growing spread pattern.
    #[default]
    Auto,
    /// One shell per press (and again after the cool time while held): `pellets` rays in a
    /// ring that push the target back.
    Pellets,
    /// Hold to charge, release to fire one ray; a full charge knocks the target into the air.
    Charge,
    /// A blade: tap for a three-step combo, hold for the heavy slash, in the air a slam.
    Blade,
}

/// One weapon's record (the source's `WeaponStats`).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct WeaponSpec {
    pub name: String,
    pub kind: WeaponKind,
    /// Damage per ray (a blade's base for its swings' factors).
    pub power: f32,
    /// Rounds per second (`Pellets`: shells per second while held).
    pub rate_of_fire: f32,
    pub magazine: i32,
    /// Rounds carried besides the magazine; -1 = unlimited.
    pub reserve: i32,
    pub reload_time: f32,
    /// Reload one round per `reload_time` (a charge rifle) instead of the whole magazine.
    pub reload_per_round: bool,
    /// Damage falloff: full up to `falloff_near` m, `falloff_min` of it from `falloff_far` m.
    pub falloff_near: f32,
    pub falloff_far: f32,
    pub falloff_min: f32,
    /// Damage multiplier on upper-body hits (1 = none).
    pub crit: f32,
    /// Move speed share while held, and while firing / charging.
    pub move_rate: f32,
    pub attack_move_rate: f32,
    /// Spread pattern size (radians per pattern step).
    pub spread: f32,
    /// `Pellets`: rays per shell and the push (m/s, braking 50 m/s² for 0.12 s).
    pub pellets: u32,
    pub push_speed: f32,
    /// `Charge`: seconds to a full charge and the damage multiplier at full.
    pub charge_time: f32,
    pub charge_power: f32,
    /// Aim (right mouse) zoom field of view in degrees; 0 = no zoom.
    pub zoom_fov: f32,
    /// Ray reach (m).
    pub range: f32,
    pub tracer_color: Color,
}

impl Default for WeaponSpec {
    fn default() -> Self {
        Self::rifle()
    }
}

impl WeaponSpec {
    pub fn rifle() -> Self {
        Self {
            name: "Rifle".into(),
            kind: WeaponKind::Auto,
            power: 7.0,
            rate_of_fire: 10.0,
            magazine: 30,
            reserve: 150,
            reload_time: 1.6,
            reload_per_round: false,
            falloff_near: 25.0,
            falloff_far: 50.0,
            falloff_min: 0.3,
            crit: 2.0,
            move_rate: 1.0,
            attack_move_rate: 0.8,
            spread: 0.012,
            pellets: 1,
            push_speed: 0.0,
            charge_time: 0.0,
            charge_power: 1.0,
            zoom_fov: 0.0,
            range: 120.0,
            tracer_color: Color::srgb(1.0, 0.85, 0.4),
        }
    }

    pub fn scatter() -> Self {
        Self {
            name: "Scatter".into(),
            kind: WeaponKind::Pellets,
            power: 9.0,
            rate_of_fire: 1.6,
            magazine: 6,
            reserve: 36,
            reload_time: 1.8,
            falloff_near: 10.0,
            falloff_far: 25.0,
            falloff_min: 0.2,
            crit: 1.5,
            attack_move_rate: 0.85,
            spread: 0.045,
            pellets: 5,
            push_speed: 9.0,
            range: 60.0,
            tracer_color: Color::srgb(1.0, 0.6, 0.3),
            ..Self::rifle()
        }
    }

    pub fn rail() -> Self {
        Self {
            name: "Rail".into(),
            kind: WeaponKind::Charge,
            power: 30.0,
            rate_of_fire: 1.2,
            magazine: 4,
            reserve: 16,
            reload_time: 0.9,
            reload_per_round: true,
            falloff_near: 200.0,
            falloff_far: 300.0,
            falloff_min: 1.0,
            crit: 1.5,
            move_rate: 0.9,
            attack_move_rate: 0.5,
            spread: 0.0,
            charge_time: 1.5,
            charge_power: 2.5,
            zoom_fov: 25.0,
            range: 250.0,
            tracer_color: Color::srgb(0.4, 0.8, 1.0),
            ..Self::rifle()
        }
    }

    pub fn blade() -> Self {
        Self {
            name: "Blade".into(),
            kind: WeaponKind::Blade,
            power: 12.0,
            rate_of_fire: 0.0,
            magazine: 0,
            reserve: 0,
            reload_time: 0.0,
            crit: 1.0,
            move_rate: 1.1,
            attack_move_rate: 0.3,
            spread: 0.0,
            range: 0.0,
            tracer_color: Color::srgb(0.9, 0.95, 1.0),
            ..Self::rifle()
        }
    }

    pub fn melee(&self) -> bool {
        self.kind == WeaponKind::Blade
    }

    /// The falloff as (near, far, min share), or None when it never drops.
    pub fn falloff(&self) -> Option<(f32, f32, f32)> {
        (self.falloff_min < 1.0 && self.falloff_far > self.falloff_near).then_some((self.falloff_near, self.falloff_far, self.falloff_min))
    }
}

/// A fighter: the player or the bot. Put it on the object with the `CharacterController3d`
/// (its `keyboard` off: the game drives it). `kit` names `ArenaRules` weapons for the slots 1-4.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Fighter {
    pub team: u8,
    pub kit: Vec<String>,
}

impl Default for Fighter {
    fn default() -> Self {
        Self { team: 0, kit: vec!["Rifle".into(), "Scatter".into(), "Rail".into(), "Blade".into()] }
    }
}

/// This fighter reads the keyboard and mouse (the project's input actions) and aims with the
/// `ThirdPersonCamera` named in `camera`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct PlayerControlled {
    #[reflect(@editor_runtime::AssetField::Object)]
    pub camera: String,
}

impl Default for PlayerControlled {
    fn default() -> Self {
        Self { camera: "Main Camera".into() }
    }
}

/// This fighter is driven by the bot AI.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct BotBrain {
    /// 0..1: aim error, reaction time, how often it hops or dodges.
    pub skill: f32,
    /// How far it sees (m).
    pub sight: f32,
    /// Below this share of its HP it breaks off to a cover point.
    pub cover_below: f32,
    /// How long it stays in cover before fighting again (s).
    pub cover_time: f32,
}

impl Default for BotBrain {
    fn default() -> Self {
        Self { skill: 0.5, sight: 60.0, cover_below: 0.35, cover_time: 3.0 }
    }
}

/// A place the bot hides at: behind something that blocks the line to its enemy.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct CoverPoint;

/// What a HUD object (`HudText` / `HudBar` / `HudImage`) shows.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum HudKind {
    #[default]
    PlayerHp,
    PlayerSp,
    /// "Rifle  24 / 150".
    Ammo,
    /// The charge of a charge weapon, empty otherwise.
    Charge,
    /// Kills and deaths.
    Score,
    /// Respawn countdown, low SP, reloading.
    Message,
    /// The bot's health (a `HudBar` following the bot).
    BotHp,
    /// The crosshair (the "Hit Marker" object, an engine `HudHitMarker`, flashes round it on a hit).
    Crosshair,
}

#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct HudSlot {
    pub kind: HudKind,
}

/// The visible model under a fighter: the game turns it to show the pose (a dodge lean, lying
/// down after a knock-back or death).
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct FighterVisual;

/// A weapon model under a fighter: shown while that weapon (by its `ArenaRules` name) is held.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct WeaponModel {
    pub weapon: String,
}

/// Runtime numbers of a fighter while playing, reflected so the Inspector and
/// `editor.entity` can read them (the game writes it; edits are overwritten). Runtime-only
/// (`LiveState`): shown read-only, not offered in Add Component, never saved.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone, LiveState)]
pub struct FighterStatus {
    pub hp: f32,
    pub sp: f32,
    pub state: String,
    pub weapon: String,
    pub mag: i32,
    pub reserve: i32,
    pub grounded: bool,
    pub kills: u32,
    pub deaths: u32,
}
