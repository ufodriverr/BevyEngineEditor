//! Animator Controller files (`*.animator.ron`), like Unity's `.controller`:
//! parameters, states (each plays one clip of the model), the default state
//! and the transitions between states with their conditions.
//!
//! The gameplay crate's `Animator` component runs a controller on a glTF
//! model, scripts set its parameters (`anim_set_float("Speed", 3.0)`), and
//! the editor edits the file in the Inspector. The data, the rules of the
//! state machine ([`AnimatorMachine`]) and the messages between them live
//! here, so those crates share them without depending on each other.
//!
//! Like Unity's, a controller has **layers**: the Base Layer is the
//! top-level `states` / `transitions` / `default_state` (older files are
//! just that), the others ([`AnimatorLayer`], in `layers`) each run their
//! own state machine on the same parameters, blended over the layers below
//! by their weight (Override or Additive), limited to the bones of their
//! Avatar Mask (`*.mask.ron`, [`mask`]). A state plays a clip or a
//! **blend tree** ([`blend`]), and may have **animation events**
//! ([`events`]). [`playback`] has the per-layer crossfade and time rules,
//! [`root_motion`] Unity's Apply Root Motion (the Base Layer's clips move
//! the object) and [`additive`] the pose math of Additive layers.
//!
//! ```ron
//! (
//!     parameters: [(name: "Speed", default: Float(0.0)), (name: "Jump", default: Trigger(false))],
//!     states: [
//!         (name: "Idle", clip: "Idle", speed: 1.0, looped: true),
//!         (name: "Run", clip: "Run", speed: 1.0, looped: true),
//!     ],
//!     default_state: "Idle",
//!     transitions: [
//!         (from: State("Idle"), to: "Run", conditions: [(parameter: "Speed", test: Greater(0.1))], duration: 0.15),
//!         (from: State("Run"), to: "Idle", conditions: [(parameter: "Speed", test: Less(0.1))], duration: 0.15),
//!     ],
//! )
//! ```

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::components::ReflectLiveState;

pub mod additive;
pub mod blend;
pub mod events;
pub mod mask;
pub mod playback;
pub mod root_motion;

pub use blend::{BlendChild, BlendLeaf, BlendMotion, BlendTree, BlendTreeKind};
pub use events::{AnimationEventFired, EventArgument, StateEvent};
pub use mask::{AvatarMask, AvatarMaskAsset, AvatarMaskLoader, is_mask_file};
pub use root_motion::{RootMotionBake, RootMotionMode};

/// File extension of Animator Controllers (without the leading dot).
pub const ANIMATOR_EXTENSION: &str = "animator.ron";

pub fn is_animator_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".animator.ron")
}

/// A parameter's value: its default in the file, its value while the
/// Animator runs. The variant is the parameter's type (Unity's Float, Int,
/// Bool, Trigger); a Trigger is `true` while it is set.
#[derive(Serialize, Deserialize, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Debug, PartialEq, Clone)]
pub enum AnimatorValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    Trigger(bool),
}

impl AnimatorValue {
    /// The type's name ("Float", "Int", "Bool", "Trigger").
    pub fn kind_name(self) -> &'static str {
        match self {
            AnimatorValue::Float(_) => "Float",
            AnimatorValue::Int(_) => "Int",
            AnimatorValue::Bool(_) => "Bool",
            AnimatorValue::Trigger(_) => "Trigger",
        }
    }

    pub fn same_kind(self, other: AnimatorValue) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

/// A parameter: its name and type with its default value.
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq)]
#[reflect(Debug, PartialEq, Clone)]
pub struct AnimatorParameter {
    pub name: String,
    pub default: AnimatorValue,
}

/// A state: plays one clip of the model, or a blend tree of clips.
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq)]
#[serde(default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct ControllerState {
    pub name: String,
    /// The clip (Unity's Motion): a reference `"<model path>#<clip name>"`
    /// (what the editor stores: it plays on any model, retargeted when the
    /// object shows another model), or a plain name / number ("0", "1"…) of
    /// the object's own model's clip (older files).
    pub clip: String,
    /// Playback speed (1 = normal; the Animator's own speed multiplies it).
    pub speed: f32,
    /// Repeat the clip (Unity's Loop Time); otherwise it holds its last frame.
    pub looped: bool,
    /// Where the Animator window draws it (its center, in graph units).
    /// None: not placed yet (older files), the window lays it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<Vec2>,
    /// Unity's Motion set to a Blend Tree: Some: the state plays this tree
    /// (all its clips, weighted by its parameters) and `clip` is not used;
    /// None: it plays `clip`. Read it through [`Self::motion`].
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(ignore)]
    pub blend_tree: Option<BlendTree>,
    /// Animation events on its motion (Unity's AnimationEvent), at
    /// normalized times.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<StateEvent>,
    /// Unity's Bake Into Pose options of its clips (all of a blend tree's):
    /// what of the root bone's motion stays in the pose when the object's
    /// Animator applies root motion (see [`root_motion`]).
    #[serde(skip_serializing_if = "RootMotionBake::is_default")]
    pub root_motion: RootMotionBake,
}

impl Default for ControllerState {
    fn default() -> Self {
        Self {
            name: String::new(),
            clip: String::new(),
            speed: 1.0,
            looped: true,
            position: None,
            blend_tree: None,
            events: Vec::new(),
            root_motion: RootMotionBake::default(),
        }
    }
}

/// What a state plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StateMotion<'a> {
    Clip(&'a str),
    Tree(&'a BlendTree),
}

impl ControllerState {
    /// What it plays: its blend tree when it has one, else its clip.
    pub fn motion(&self) -> StateMotion<'_> {
        match &self.blend_tree {
            Some(t) => StateMotion::Tree(t),
            None => StateMotion::Clip(&self.clip),
        }
    }

    /// Every clip it plays (one, or a blend tree's leaves), with time scales.
    pub fn leaves(&self) -> Vec<BlendLeaf<'_>> {
        match self.motion() {
            StateMotion::Clip(clip) => vec![BlendLeaf { clip, time_scale: 1.0 }],
            StateMotion::Tree(t) => t.leaves(),
        }
    }

    /// The weight of each of [`Self::leaves`] for these parameter values.
    pub fn leaf_weights(&self, params: &AnimatorParams) -> Vec<f32> {
        match self.motion() {
            StateMotion::Clip(_) => vec![1.0],
            StateMotion::Tree(t) => t.leaf_weights(&|name| params.float(name)),
        }
    }
}

/// How a layer goes over the layers below it (Unity's Blending).
#[derive(Serialize, Deserialize, Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Debug, PartialEq, Clone, Default)]
pub enum LayerBlending {
    /// Its pose replaces theirs, by its weight.
    #[default]
    Override,
    /// Its clips' change from their first frame is added to the pose below,
    /// by its weight (Unity's Additive; see [`additive`]).
    Additive,
}

fn one() -> f32 {
    1.0
}

/// A layer over the Base Layer (Unity's Animator layer): its own state
/// machine on the controller's parameters, its weight, how it blends and
/// which bones it drives.
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq)]
#[serde(default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct AnimatorLayer {
    pub name: String,
    /// How much it counts, 0..1 (scripts: `anim_set_layer_weight`).
    #[serde(default = "one")]
    pub weight: f32,
    pub blending: LayerBlending,
    /// An Avatar Mask file (`*.mask.ron`): the bones it drives. Empty: all.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mask: String,
    pub states: Vec<ControllerState>,
    pub default_state: String,
    pub transitions: Vec<AnimatorTransition>,
    #[serde(skip_serializing_if = "GraphPositions::is_unset")]
    pub graph: GraphPositions,
}

impl Default for AnimatorLayer {
    fn default() -> Self {
        Self {
            name: String::new(),
            weight: 1.0,
            blending: LayerBlending::Override,
            mask: String::new(),
            states: Vec::new(),
            default_state: String::new(),
            transitions: Vec::new(),
            graph: GraphPositions::default(),
        }
    }
}

/// One layer's state machine, borrowed from the controller (the Base Layer
/// or one of `layers`): what [`AnimatorMachine`] runs.
#[derive(Clone, Copy, Debug)]
pub struct LayerView<'a> {
    pub states: &'a [ControllerState],
    pub transitions: &'a [AnimatorTransition],
    pub default_state: &'a str,
}

impl<'a> From<&'a AnimatorController> for LayerView<'a> {
    fn from(c: &'a AnimatorController) -> Self {
        LayerView { states: &c.states, transitions: &c.transitions, default_state: &c.default_state }
    }
}

impl<'a> From<&'a AnimatorLayer> for LayerView<'a> {
    fn from(l: &'a AnimatorLayer) -> Self {
        LayerView { states: &l.states, transitions: &l.transitions, default_state: &l.default_state }
    }
}

impl LayerView<'_> {
    pub fn state_index(&self, name: &str) -> Option<usize> {
        self.states.iter().position(|s| s.name == name)
    }

    /// The transition to take now from state `current` whose motion has
    /// played `normalized` far: Any State transitions first, then the
    /// state's own, each in file order; the first whose conditions all hold
    /// (and whose exit time has come) wins. A transition with neither
    /// conditions nor an exit time is never taken (as in Unity).
    pub fn pick_transition(&self, current: usize, normalized: f32, params: &AnimatorParams) -> Option<usize> {
        let state = self.states.get(current)?;
        let any = self.transitions.iter().enumerate().filter(|(_, t)| t.from == TransitionFrom::AnyState);
        let own = self
            .transitions
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(&t.from, TransitionFrom::State(s) if *s == state.name));
        for (i, t) in any.chain(own) {
            let Some(to) = self.state_index(&t.to) else { continue };
            if t.from == TransitionFrom::AnyState && to == current && !t.can_transition_to_self {
                continue;
            }
            if t.conditions.is_empty() && t.exit_time.is_none() {
                continue;
            }
            if t.exit_time.is_some_and(|x| !exit_time_reached(x, normalized, state.looped)) {
                continue;
            }
            if t.conditions.iter().all(|c| c.met(params)) {
                return Some(i);
            }
        }
        None
    }
}

/// Where the Animator window draws its Entry, Any State and Exit nodes
/// (centers, in graph units). None: not placed yet, the window lays it out.
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq, Default)]
#[serde(default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct GraphPositions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<Vec2>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub any_state: Option<Vec2>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<Vec2>,
}

impl GraphPositions {
    /// Nothing placed: the file leaves the field out.
    pub fn is_unset(&self) -> bool {
        self.entry.is_none() && self.any_state.is_none() && self.exit.is_none()
    }
}

/// Where a transition starts: one state, or Unity's Any State (checked
/// first, whatever plays).
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq, Eq, Hash)]
#[reflect(Debug, PartialEq, Clone)]
pub enum TransitionFrom {
    AnyState,
    State(String),
}

/// What a condition checks a parameter for. Float: Greater / Less; Int:
/// Greater / Less / Equals / NotEqual; Bool: IsTrue / IsFalse; Trigger:
/// IsTrue (it is set).
#[derive(Serialize, Deserialize, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Debug, PartialEq, Clone)]
pub enum ConditionTest {
    IsTrue,
    IsFalse,
    Greater(f32),
    Less(f32),
    Equals(f32),
    NotEqual(f32),
}

impl ConditionTest {
    pub fn label(self) -> &'static str {
        match self {
            ConditionTest::IsTrue => "is true",
            ConditionTest::IsFalse => "is false",
            ConditionTest::Greater(_) => ">",
            ConditionTest::Less(_) => "<",
            ConditionTest::Equals(_) => "==",
            ConditionTest::NotEqual(_) => "!=",
        }
    }

    /// The number it compares with, for the tests that have one.
    pub fn threshold(self) -> Option<f32> {
        match self {
            ConditionTest::IsTrue | ConditionTest::IsFalse => None,
            ConditionTest::Greater(x) | ConditionTest::Less(x) | ConditionTest::Equals(x) | ConditionTest::NotEqual(x) => Some(x),
        }
    }

    /// The tests a parameter of this type can use (the first is the usual one).
    pub fn choices(kind: AnimatorValue) -> &'static [ConditionTest] {
        match kind {
            AnimatorValue::Float(_) => &[ConditionTest::Greater(0.0), ConditionTest::Less(0.0)],
            AnimatorValue::Int(_) => &[ConditionTest::Equals(0.0), ConditionTest::NotEqual(0.0), ConditionTest::Greater(0.0), ConditionTest::Less(0.0)],
            AnimatorValue::Bool(_) => &[ConditionTest::IsTrue, ConditionTest::IsFalse],
            AnimatorValue::Trigger(_) => &[ConditionTest::IsTrue],
        }
    }

    /// Whether the test fits a parameter of this type.
    pub fn fits(self, kind: AnimatorValue) -> bool {
        Self::choices(kind).iter().any(|c| std::mem::discriminant(c) == std::mem::discriminant(&self))
    }

    /// The same test with another threshold (tests without one stay as they are).
    pub fn with_threshold(self, x: f32) -> Self {
        match self {
            ConditionTest::Greater(_) => ConditionTest::Greater(x),
            ConditionTest::Less(_) => ConditionTest::Less(x),
            ConditionTest::Equals(_) => ConditionTest::Equals(x),
            ConditionTest::NotEqual(_) => ConditionTest::NotEqual(x),
            other => other,
        }
    }

    /// Whether a parameter's value passes the test (a test that doesn't fit
    /// the value's type never does).
    pub fn passes(self, value: AnimatorValue) -> bool {
        match (value, self) {
            (AnimatorValue::Float(v), ConditionTest::Greater(x)) => v > x,
            (AnimatorValue::Float(v), ConditionTest::Less(x)) => v < x,
            (AnimatorValue::Int(v), ConditionTest::Greater(x)) => (v as f32) > x,
            (AnimatorValue::Int(v), ConditionTest::Less(x)) => (v as f32) < x,
            (AnimatorValue::Int(v), ConditionTest::Equals(x)) => v as f32 == x,
            (AnimatorValue::Int(v), ConditionTest::NotEqual(x)) => v as f32 != x,
            (AnimatorValue::Bool(v), ConditionTest::IsTrue) | (AnimatorValue::Trigger(v), ConditionTest::IsTrue) => v,
            (AnimatorValue::Bool(v), ConditionTest::IsFalse) => !v,
            _ => false,
        }
    }
}

/// One condition of a transition: a parameter and its test.
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq)]
#[reflect(Debug, PartialEq, Clone)]
pub struct TransitionCondition {
    pub parameter: String,
    pub test: ConditionTest,
}

impl TransitionCondition {
    /// Whether the condition holds now (an unknown parameter never does).
    pub fn met(&self, params: &AnimatorParams) -> bool {
        params.get(&self.parameter).is_some_and(|v| self.test.passes(v))
    }
}

/// A transition: from a state (or Any State) to a state, taken when all
/// its conditions hold (and its exit time has come, when it has one).
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq)]
#[serde(default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct AnimatorTransition {
    pub from: TransitionFrom,
    /// The state it goes to.
    pub to: String,
    /// All must hold (none: only the exit time decides).
    pub conditions: Vec<TransitionCondition>,
    /// Crossfade time in seconds (Unity's Transition Duration, in seconds).
    pub duration: f32,
    /// Unity's Has Exit Time / Exit Time: wait until the state's clip has
    /// played this far (1 = its end; 0.75 on a looping clip = at 75 % of a loop).
    pub exit_time: Option<f32>,
    /// Any State only: may it restart the state that plays now?
    pub can_transition_to_self: bool,
}

impl Default for AnimatorTransition {
    fn default() -> Self {
        Self {
            from: TransitionFrom::AnyState,
            to: String::new(),
            conditions: Vec::new(),
            duration: 0.15,
            exit_time: None,
            can_transition_to_self: false,
        }
    }
}

/// An Animator Controller file's contents.
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq, Default)]
#[serde(default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct AnimatorController {
    pub parameters: Vec<AnimatorParameter>,
    pub states: Vec<ControllerState>,
    /// The state it starts in (Unity's orange default state).
    pub default_state: String,
    pub transitions: Vec<AnimatorTransition>,
    /// The Animator window's Entry / Any State / Exit node positions (the
    /// states keep their own in [`ControllerState::position`]).
    #[serde(skip_serializing_if = "GraphPositions::is_unset")]
    pub graph: GraphPositions,
    /// The layers over the Base Layer (layer 1, 2...), Unity's Animator layers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<AnimatorLayer>,
}

/// The Base Layer's name (layer 0: the controller's own states).
pub const BASE_LAYER: &str = "Base Layer";

/// Whether a state's exit time has come: `normalized` is how far its clip
/// has played (0 = start, 1 = end, 2.5 = halfway through the third loop).
/// On a looping clip an exit time under 1 comes once every loop, at that
/// point of the loop (as Unity's); otherwise once the clip has played that far.
pub fn exit_time_reached(exit_time: f32, normalized: f32, looped: bool) -> bool {
    if looped && exit_time < 1.0 { normalized.fract() >= exit_time } else { normalized >= exit_time }
}

impl AnimatorController {
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::default().struct_names(false);
        ron::ser::to_string_pretty(self, config).unwrap_or_default()
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str::<Self>(text).map_err(|e| e.to_string())
    }

    /// What Assets ▸ Create ▸ Animator Controller writes: a character's
    /// Idle / Run / Jump driven by Speed, Grounded and a Jump trigger
    /// (`scripts/character_animator.rhai` feeds them).
    pub fn starter() -> Self {
        let state = |name: &str, looped: bool| ControllerState { name: name.into(), clip: name.into(), looped, ..default() };
        let cond = |parameter: &str, test: ConditionTest| TransitionCondition { parameter: parameter.into(), test };
        let from = |s: &str| TransitionFrom::State(s.into());
        Self {
            parameters: vec![
                AnimatorParameter { name: "Speed".into(), default: AnimatorValue::Float(0.0) },
                AnimatorParameter { name: "Grounded".into(), default: AnimatorValue::Bool(true) },
                AnimatorParameter { name: "Jump".into(), default: AnimatorValue::Trigger(false) },
            ],
            states: vec![state("Idle", true), state("Run", true), state("Jump", false)],
            default_state: "Idle".into(),
            transitions: vec![
                AnimatorTransition {
                    from: from("Idle"),
                    to: "Run".into(),
                    conditions: vec![cond("Speed", ConditionTest::Greater(0.1))],
                    ..default()
                },
                AnimatorTransition {
                    from: from("Run"),
                    to: "Idle".into(),
                    conditions: vec![cond("Speed", ConditionTest::Less(0.1))],
                    ..default()
                },
                AnimatorTransition {
                    from: TransitionFrom::AnyState,
                    to: "Jump".into(),
                    conditions: vec![cond("Jump", ConditionTest::IsTrue)],
                    duration: 0.1,
                    ..default()
                },
                AnimatorTransition {
                    from: from("Jump"),
                    to: "Idle".into(),
                    conditions: vec![cond("Grounded", ConditionTest::IsTrue)],
                    exit_time: Some(0.3),
                    ..default()
                },
            ],
            graph: GraphPositions::default(),
            layers: Vec::new(),
        }
    }

    pub fn state_index(&self, name: &str) -> Option<usize> {
        self.states.iter().position(|s| s.name == name)
    }

    pub fn parameter(&self, name: &str) -> Option<&AnimatorParameter> {
        self.parameters.iter().find(|p| p.name == name)
    }

    /// The transition to take now from state `current` whose clip has played
    /// `normalized` far: Any State transitions first, then the state's own,
    /// each in file order; the first whose conditions all hold (and whose
    /// exit time has come) wins. A transition with neither conditions nor an
    /// exit time is never taken (as in Unity; see [`Self::problems`]).
    pub fn pick_transition(&self, current: usize, normalized: f32, params: &AnimatorParams) -> Option<usize> {
        LayerView::from(self).pick_transition(current, normalized, params)
    }

    /// How many layers it has (the Base Layer and `layers`).
    pub fn layer_count(&self) -> usize {
        1 + self.layers.len()
    }

    /// Layer `k`'s name ("Base Layer" for 0).
    pub fn layer_name(&self, k: usize) -> Option<&str> {
        match k {
            0 => Some(BASE_LAYER),
            k => self.layers.get(k - 1).map(|l| l.name.as_str()),
        }
    }

    /// The layer named `name` (0 = the Base Layer).
    pub fn layer_index(&self, name: &str) -> Option<usize> {
        if name == BASE_LAYER {
            return Some(0);
        }
        self.layers.iter().position(|l| l.name == name).map(|i| i + 1)
    }

    /// Layer `k`'s state machine (0: the Base Layer).
    pub fn layer_view(&self, k: usize) -> Option<LayerView<'_>> {
        match k {
            0 => Some(LayerView::from(self)),
            k => self.layers.get(k - 1).map(LayerView::from),
        }
    }

    /// Layer `k` as a controller of its own (its states, transitions and
    /// graph, the parameters shared), so the editor's graph and lists edit
    /// any layer the same way; [`Self::set_layer_from`] puts it back.
    pub fn layer_controller(&self, k: usize) -> Option<AnimatorController> {
        let (states, transitions, default_state, graph) = match k {
            0 => (&self.states, &self.transitions, &self.default_state, &self.graph),
            k => {
                let l = self.layers.get(k - 1)?;
                (&l.states, &l.transitions, &l.default_state, &l.graph)
            }
        };
        Some(AnimatorController {
            parameters: self.parameters.clone(),
            states: states.clone(),
            default_state: default_state.clone(),
            transitions: transitions.clone(),
            graph: graph.clone(),
            layers: Vec::new(),
        })
    }

    /// Put an edited [`Self::layer_controller`] back as layer `k` (with its
    /// parameters, which every layer shares).
    pub fn set_layer_from(&mut self, k: usize, edited: AnimatorController) {
        self.parameters = edited.parameters;
        match k {
            0 => {
                self.states = edited.states;
                self.transitions = edited.transitions;
                self.default_state = edited.default_state;
                self.graph = edited.graph;
            }
            k => {
                if let Some(l) = self.layers.get_mut(k - 1) {
                    l.states = edited.states;
                    l.transitions = edited.transitions;
                    l.default_state = edited.default_state;
                    l.graph = edited.graph;
                }
            }
        }
    }

    /// Every clip reference its states play, in every layer (blend tree
    /// leaves too), each once.
    pub fn all_clips(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        let layers = std::iter::once(self.states.as_slice()).chain(self.layers.iter().map(|l| l.states.as_slice()));
        for states in layers {
            for s in states {
                for leaf in s.leaves() {
                    let clip = leaf.clip.trim();
                    if !clip.is_empty() && !out.contains(&clip) {
                        out.push(clip);
                    }
                }
            }
        }
        out
    }

    /// The Avatar Mask files its layers use, each once.
    pub fn masks(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for l in &self.layers {
            let m = l.mask.trim();
            if !m.is_empty() && !out.contains(&m) {
                out.push(m);
            }
        }
        out
    }

    /// What is wrong with the controller, in words for the Inspector (empty
    /// when it is fine).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, p) in self.parameters.iter().enumerate() {
            if p.name.trim().is_empty() {
                out.push(format!("Parameter {} has no name.", i + 1));
            } else if self.parameters[..i].iter().any(|o| o.name == p.name) {
                out.push(format!("Two parameters are named '{}'.", p.name));
            }
        }
        for k in 0..self.layer_count() {
            let Some(view) = self.layer_view(k) else { continue };
            // The Base Layer's problems read as before; another layer's name it.
            let prefix = if k == 0 { String::new() } else { format!("Layer '{}': ", self.layer_name(k).unwrap_or("?")) };
            let mut layer = self.layer_problems(view);
            if k > 0 {
                let l = &self.layers[k - 1];
                if l.name.trim().is_empty() {
                    out.push(format!("Layer {} has no name.", k + 1));
                } else if l.name == BASE_LAYER || self.layers[..k - 1].iter().any(|o| o.name == l.name) {
                    out.push(format!("Two layers are named '{}'.", l.name));
                }
                if !l.mask.trim().is_empty() && !is_mask_file(&l.mask) {
                    layer.push(format!("its mask '{}' is not an Avatar Mask (*.mask.ron).", l.mask));
                }
            }
            out.extend(layer.into_iter().map(|p| format!("{prefix}{p}")));
        }
        out
    }

    /// One layer's problems (states, transitions, blend trees, events).
    fn layer_problems(&self, view: LayerView<'_>) -> Vec<String> {
        let mut out = Vec::new();
        if view.states.is_empty() {
            out.push("It has no states: add one.".to_string());
        } else if view.state_index(view.default_state).is_none() {
            out.push(format!("The default state '{}' is not one of its states.", view.default_state));
        }
        let kind_of = |name: &str| self.parameter(name).map(|p| p.default.kind_name());
        for (i, s) in view.states.iter().enumerate() {
            if s.name.trim().is_empty() {
                out.push(format!("State {} has no name.", i + 1));
            } else if view.states[..i].iter().any(|o| o.name == s.name) {
                out.push(format!("Two states are named '{}'.", s.name));
            }
            match s.motion() {
                StateMotion::Clip(clip) if clip.trim().is_empty() => out.push(format!("State '{}' has no clip.", s.name)),
                StateMotion::Clip(_) => {}
                StateMotion::Tree(t) => t.problems(&format!("State '{}'", s.name), &kind_of, &mut out),
            }
            for (k, e) in s.events.iter().enumerate() {
                if e.function.trim().is_empty() {
                    out.push(format!("State '{}': event {} has no function name.", s.name, k + 1));
                }
            }
        }
        for t in view.transitions {
            let label = transition_label(t);
            if let TransitionFrom::State(s) = &t.from
                && view.state_index(s).is_none()
            {
                out.push(format!("{label}: there is no state '{s}'."));
            }
            if view.state_index(&t.to).is_none() {
                out.push(format!("{label}: there is no state '{}'.", t.to));
            }
            if t.conditions.is_empty() && t.exit_time.is_none() {
                out.push(format!("{label} is never taken: give it a condition or an exit time."));
            }
            for c in &t.conditions {
                match self.parameter(&c.parameter) {
                    None => out.push(format!("{label}: there is no parameter '{}'.", c.parameter)),
                    Some(p) if !c.test.fits(p.default) => out.push(format!(
                        "{label}: '{}' is a {}, it can't be tested with '{}'.",
                        c.parameter,
                        p.default.kind_name(),
                        c.test.label()
                    )),
                    Some(_) => {}
                }
            }
        }
        out
    }

    /// Rename a state and every transition naming it (and the default state).
    pub fn rename_state(&mut self, old: &str, new: &str) {
        for s in self.states.iter_mut().filter(|s| s.name == old) {
            s.name = new.to_string();
        }
        if self.default_state == old {
            self.default_state = new.to_string();
        }
        for t in &mut self.transitions {
            if t.to == old {
                t.to = new.to_string();
            }
            if t.from == TransitionFrom::State(old.to_string()) {
                t.from = TransitionFrom::State(new.to_string());
            }
        }
    }

    /// Rename a parameter and every condition and blend tree reading it (in every layer).
    pub fn rename_parameter(&mut self, old: &str, new: &str) {
        for p in self.parameters.iter_mut().filter(|p| p.name == old) {
            p.name = new.to_string();
        }
        let layers = std::iter::once((&mut self.states, &mut self.transitions))
            .chain(self.layers.iter_mut().map(|l| (&mut l.states, &mut l.transitions)));
        for (states, transitions) in layers {
            for c in transitions.iter_mut().flat_map(|t| t.conditions.iter_mut()).filter(|c| c.parameter == old) {
                c.parameter = new.to_string();
            }
            for t in states.iter_mut().filter_map(|s| s.blend_tree.as_mut()) {
                t.rename_parameter(old, new);
            }
        }
    }
}

/// "Idle -> Run", "Any State -> Jump" (plain ASCII: the editor's UI font
/// has no arrow).
pub fn transition_label(t: &AnimatorTransition) -> String {
    match &t.from {
        TransitionFrom::AnyState => format!("Any State -> {}", t.to),
        TransitionFrom::State(s) => format!("{s} -> {}", t.to),
    }
}

/// A parameter's live value, by name.
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Debug, PartialEq, Clone)]
pub struct NamedValue {
    pub name: String,
    pub value: AnimatorValue,
}

/// The values of an Animator's parameters while it runs.
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct AnimatorParams {
    pub values: Vec<NamedValue>,
}

impl AnimatorParams {
    /// The controller's parameters with their defaults, except the ones
    /// `keep` has with the same name and type (values set before the
    /// controller loaded, or before its file was edited while playing).
    pub fn for_controller(c: &AnimatorController, keep: &AnimatorParams) -> Self {
        let values = c
            .parameters
            .iter()
            .map(|p| {
                let value = keep.get(&p.name).filter(|v| v.same_kind(p.default)).unwrap_or(p.default);
                NamedValue { name: p.name.clone(), value }
            })
            .collect();
        Self { values }
    }

    pub fn get(&self, name: &str) -> Option<AnimatorValue> {
        self.values.iter().find(|v| v.name == name).map(|v| v.value)
    }

    /// A parameter as a number, for blend trees: a Float, an Int as a
    /// number, a Bool / Trigger 1 or 0; 0 when there is none.
    pub fn float(&self, name: &str) -> f32 {
        match self.get(name) {
            Some(AnimatorValue::Float(v)) => v,
            Some(AnimatorValue::Int(v)) => v as f32,
            Some(AnimatorValue::Bool(v) | AnimatorValue::Trigger(v)) => f32::from(u8::from(v)),
            None => 0.0,
        }
    }

    /// Set a parameter; it must exist and have the value's type.
    pub fn set(&mut self, name: &str, value: AnimatorValue) -> Result<(), String> {
        let i = self.check(name, value)?;
        self.values[i].value = value;
        Ok(())
    }

    /// Whether [`Self::set`] would take this value: the parameter's index,
    /// or why not (no such parameter, naming the ones it has; another type).
    pub fn check(&self, name: &str, value: AnimatorValue) -> Result<usize, String> {
        let Some(i) = self.values.iter().position(|v| v.name == name) else {
            return Err(format!("no parameter '{name}'; it has: {}", self.describe()));
        };
        let v = &self.values[i];
        if !v.value.same_kind(value) {
            return Err(format!("'{name}' is a {} parameter, not a {}", v.value.kind_name(), value.kind_name()));
        }
        Ok(i)
    }

    /// Set a parameter of a controller that hasn't loaded yet: kept as it
    /// is, and [`Self::for_controller`] keeps it if the controller has it.
    pub fn set_unchecked(&mut self, name: &str, value: AnimatorValue) {
        match self.values.iter_mut().find(|v| v.name == name) {
            Some(v) => v.value = value,
            None => self.values.push(NamedValue { name: name.to_string(), value }),
        }
    }

    /// A transition was taken: the triggers its conditions test are used up
    /// (Unity resets a trigger when a transition consumes it).
    pub fn consume_triggers(&mut self, conditions: &[TransitionCondition]) {
        for c in conditions {
            if let Some(v) = self.values.iter_mut().find(|v| v.name == c.parameter)
                && let AnimatorValue::Trigger(_) = v.value
            {
                v.value = AnimatorValue::Trigger(false);
            }
        }
    }

    /// "Speed (Float), Jump (Trigger)", for error messages.
    pub fn describe(&self) -> String {
        if self.values.is_empty() {
            return "no parameters".into();
        }
        self.values.iter().map(|v| format!("{} ({})", v.name, v.value.kind_name())).collect::<Vec<_>>().join(", ")
    }
}

/// Whether the machine is blending into its state or just playing it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AnimatorPhase {
    Playing,
    /// Crossfading into the current state; no transition is checked until
    /// it is done (Unity's default: transitions are not interrupted).
    /// `transition`: the index of the transition taken (into
    /// `AnimatorController::transitions`), None when a script's `anim_play` cut in.
    Crossfading { remaining: f32, transition: Option<usize> },
}

/// A state to start playing, and over how many seconds to crossfade into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnterState {
    pub state: usize,
    pub fade: f32,
}

/// A running controller: which state plays and whether it is still blending
/// in. Every change goes through [`Self::step`] (transitions) or
/// [`Self::enter`] (a script's `anim_play`).
#[derive(Clone, Debug, PartialEq)]
pub struct AnimatorMachine {
    /// Index into `AnimatorController::states`.
    pub current: usize,
    pub phase: AnimatorPhase,
}

impl AnimatorMachine {
    /// Start in the layer's default state (a controller: its Base Layer's).
    pub fn start<'a>(layer: impl Into<LayerView<'a>>) -> Result<(Self, EnterState), String> {
        let c: LayerView<'a> = layer.into();
        let state = c
            .state_index(c.default_state)
            .ok_or_else(|| format!("the default state '{}' is not one of its states", c.default_state))?;
        Ok((Self { current: state, phase: AnimatorPhase::Playing }, EnterState { state, fade: 0.0 }))
    }

    /// One frame (`dt` seconds): a crossfade goes on, else the first
    /// transition whose conditions hold is taken (its triggers used up).
    /// `normalized`: how far the current state's clip has played. Returns the
    /// state to play when it changed.
    pub fn step<'a>(&mut self, layer: impl Into<LayerView<'a>>, params: &mut AnimatorParams, normalized: f32, dt: f32) -> Option<EnterState> {
        let c: LayerView<'a> = layer.into();
        if let AnimatorPhase::Crossfading { remaining, transition } = self.phase {
            let remaining = remaining - dt;
            if remaining > 0.0 {
                self.phase = AnimatorPhase::Crossfading { remaining, transition };
                return None;
            }
            self.phase = AnimatorPhase::Playing;
        }
        let i = c.pick_transition(self.current, normalized, params)?;
        let t = &c.transitions[i];
        let to = c.state_index(&t.to)?;
        params.consume_triggers(&t.conditions);
        Some(self.enter_by(to, t.duration, Some(i)))
    }

    /// Go to a state now, crossfading over `fade` seconds (0 = cut).
    pub fn enter(&mut self, state: usize, fade: f32) -> EnterState {
        self.enter_by(state, fade, None)
    }

    /// Go to a state, through transition `transition` (None: a script's `anim_play`).
    fn enter_by(&mut self, state: usize, fade: f32, transition: Option<usize>) -> EnterState {
        let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
        self.current = state;
        self.phase = if fade > 0.0 { AnimatorPhase::Crossfading { remaining: fade, transition } } else { AnimatorPhase::Playing };
        EnterState { state, fade }
    }

    /// The transition being crossfaded now (index into the controller's
    /// transitions), if one was taken.
    pub fn transition_in_progress(&self) -> Option<usize> {
        match self.phase {
            AnimatorPhase::Crossfading { transition, .. } => transition,
            AnimatorPhase::Playing => None,
        }
    }
}

/// An Animator's live view while it runs (not saved): shown in the
/// Inspector, read by scripts (`anim_state()`, `anim_get(..)`). Written by
/// the gameplay crate's Animator; scripts change it through
/// [`AnimatorRequest`]s.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, LiveState)]
pub struct AnimatorLive {
    /// The model and the controller have loaded and the Animator runs.
    pub ready: bool,
    /// The state playing (while crossfading: the one it blends into).
    pub state: String,
    /// How far the state's clip has played (0 = start, 1 = end, 2.5 =
    /// halfway through its third loop; Unity's normalizedTime).
    pub state_time: f32,
    pub crossfading: bool,
    /// While crossfading through a transition: its index in the
    /// controller's transitions (the Animator window marks its arrow).
    pub transition: Option<usize>,
    pub parameters: AnimatorParams,
    /// Every layer (0 = the Base Layer, the same as the fields above).
    pub layers: Vec<LayerLive>,
    /// Root motion while it applies (see [`root_motion`]).
    pub root_motion: RootMotionLive,
}

/// An Animator's root motion now (not saved).
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct RootMotionLive {
    /// The bone whose motion moves the object (its path in the model);
    /// empty when root motion is off.
    pub bone: String,
    /// Why there is none although it is on (no bone moves, the bone named
    /// is not in the model).
    pub problem: String,
    /// The last frame's motion: velocity (world units per second) and turn
    /// rate (degrees per second about the up axis).
    pub velocity: Vec3,
    pub angular_speed_degrees: f32,
}

/// One clip a layer's current state plays, with its weight now (a blend
/// tree's children: Unity's Animator window shows them as bars).
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct BlendLive {
    pub clip: String,
    pub weight: f32,
}

/// One layer of a running Animator.
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct LayerLive {
    pub name: String,
    /// Its weight now (the file's, or what a script set).
    pub weight: f32,
    pub state: String,
    pub state_time: f32,
    pub crossfading: bool,
    pub transition: Option<usize>,
    /// While crossfading: the state it fades out of (the strongest one
    /// still playing), and how far the crossfade is (0..1: the current
    /// state's share).
    pub from_state: String,
    pub transition_progress: f32,
    /// The current state's clips and their weights (one for a plain clip).
    pub blend: Vec<BlendLive>,
}

impl AnimatorLive {
    /// Layer `k`'s live view (0: the Base Layer).
    pub fn layer(&self, k: usize) -> Option<&LayerLive> {
        self.layers.get(k)
    }

    /// The layer a script names: its index or its name.
    pub fn find_layer(&self, layer: &AnimatorLayerRef) -> Option<usize> {
        match layer {
            AnimatorLayerRef::Index(i) => (*i < self.layers.len()).then_some(*i),
            AnimatorLayerRef::Name(n) => self.layers.iter().position(|l| l.name == *n),
        }
    }

    /// "0 Base Layer, 1 Upper Body", for error messages.
    pub fn describe_layers(&self) -> String {
        self.layers.iter().enumerate().map(|(i, l)| format!("{i} {}", l.name)).collect::<Vec<_>>().join(", ")
    }
}

/// A layer as a script names it: by index (0 = the Base Layer) or by name.
#[derive(Clone, Debug, PartialEq)]
pub enum AnimatorLayerRef {
    Index(usize),
    Name(String),
}

impl From<usize> for AnimatorLayerRef {
    fn from(index: usize) -> Self {
        AnimatorLayerRef::Index(index)
    }
}

/// A plain number (`layer_weight(e, 1)`): a negative one is no layer.
impl From<i32> for AnimatorLayerRef {
    fn from(index: i32) -> Self {
        AnimatorLayerRef::Index(usize::try_from(index).unwrap_or(usize::MAX))
    }
}

impl From<&str> for AnimatorLayerRef {
    fn from(name: &str) -> Self {
        AnimatorLayerRef::Name(name.to_string())
    }
}

impl From<String> for AnimatorLayerRef {
    fn from(name: String) -> Self {
        AnimatorLayerRef::Name(name)
    }
}

impl std::fmt::Display for AnimatorLayerRef {
    /// "1" or "'Upper Body'", for messages.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AnimatorLayerRef::Index(i) => write!(f, "{i}"),
            AnimatorLayerRef::Name(n) => write!(f, "'{n}'"),
        }
    }
}

/// What a script asks an Animator to do.
#[derive(Clone, Debug, PartialEq)]
pub enum AnimatorCommand {
    /// Set a parameter (a Trigger: `Trigger(true)` sets it, `false` resets it).
    Set { parameter: String, value: AnimatorValue },
    /// Go to a state of a layer now, crossfading over `fade` seconds
    /// (Unity's Animator.Play / CrossFadeInFixedTime with a layer). `layer`
    /// None: the Base Layer.
    Play { state: String, fade: f32, layer: Option<AnimatorLayerRef> },
    /// Set a layer's weight (Unity's Animator.SetLayerWeight); the Base
    /// Layer's is always 1.
    SetLayerWeight { layer: AnimatorLayerRef, weight: f32 },
}

/// Sent by the scripting crate after the scripts ran; the gameplay crate's
/// Animator applies them the same frame, before its transitions.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct AnimatorRequest {
    pub entity: Entity,
    pub command: AnimatorCommand,
}

/// Who takes an Animator's root motion this frame (decided once, by the
/// Animator, from its `root_motion` mode and the objects above it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootMotionReceiver {
    /// The Animator's own object moves (the gameplay crate moves its Transform).
    Transform(Entity),
    /// The object (the Animator's, or the nearest above it) with a
    /// [`RootMotionBody`]: a character controller or rigid body, moved by
    /// the physics crate as a velocity.
    Body(Entity),
    /// "Handled by Script": the Animator's object's script gets
    /// `on_animator_move(delta_pos, delta_rot)`; nothing moves by itself.
    Script(Entity),
}

/// One frame's root motion of an Animator (Unity's Animator.deltaPosition /
/// deltaRotation, and OnAnimatorMove): sent every frame it moves while
/// playing with root motion on. Rust game code can read it too.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct AnimatorMove {
    /// The object with the Animator.
    pub animator: Entity,
    pub receiver: RootMotionReceiver,
    /// The move, in world space.
    pub delta_position: Vec3,
    /// The turn, in world space (about the Animator object's up axis).
    pub delta_rotation: Quat,
    /// The frame's seconds (for a velocity: `delta_position / dt`).
    pub dt: f32,
}

/// Marks an object that takes root motion as a body (a character
/// controller, a rigid body): an Animator on it or under it hands its root
/// motion to it ([`RootMotionReceiver::Body`]). The physics crate makes its
/// components require it.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct RootMotionBody;

/// An Animator Controller file, loaded.
#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct AnimatorControllerAsset(pub AnimatorController);

#[derive(Default, TypePath)]
pub struct AnimatorControllerLoader;

impl AssetLoader for AnimatorControllerLoader {
    type Asset = AnimatorControllerAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<AnimatorControllerAsset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let c = AnimatorController::from_ron(text).map_err(|e| std::io::Error::other(format!("{}: {e}", load_context.path())))?;
        Ok(AnimatorControllerAsset(c))
    }

    fn extensions(&self) -> &[&str] {
        &[ANIMATOR_EXTENSION]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_motion_bake_is_saved_only_when_set() {
        let mut c = AnimatorController::starter();
        assert!(!c.to_ron().contains("root_motion"));
        c.states[1].root_motion = RootMotionBake { rotation: true, position_y: true, position_xz: false };
        let text = c.to_ron();
        assert!(text.contains("root_motion"), "{text}");
        let back = AnimatorController::from_ron(&text).unwrap();
        assert_eq!(back.states[1].root_motion, c.states[1].root_motion);
        assert_eq!(back.states[0].root_motion, RootMotionBake::default());
        let partial: ControllerState = ron::from_str(r#"(name: "Walk", root_motion: (position_y: true))"#).unwrap();
        assert_eq!(partial.root_motion, RootMotionBake { position_y: true, ..default() });
    }

    fn params(c: &AnimatorController) -> AnimatorParams {
        AnimatorParams::for_controller(c, &AnimatorParams::default())
    }

    #[test]
    fn ron_round_trip_and_missing_fields() {
        let c = AnimatorController::starter();
        assert_eq!(AnimatorController::from_ron(&c.to_ron()).unwrap(), c);
        let text = r#"(
            parameters: [(name: "Speed", default: Float(0.0))],
            states: [(name: "Idle", clip: "Idle")],
            default_state: "Idle",
            transitions: [(from: AnyState, to: "Idle", conditions: [(parameter: "Speed", test: Greater(1.5))])],
        )"#;
        let c = AnimatorController::from_ron(text).unwrap();
        assert_eq!(c.states[0].speed, 1.0);
        assert!(c.states[0].looped);
        assert_eq!(c.transitions[0].duration, 0.15);
        assert_eq!(c.transitions[0].exit_time, None);
        assert_eq!(c.transitions[0].conditions[0].test, ConditionTest::Greater(1.5));
        assert!(is_animator_file("animators/Hero.ANIMATOR.ron"));
        assert!(!is_animator_file("materials/hero.material.ron"));
    }

    #[test]
    fn graph_positions_are_saved_and_optional() {
        // A file without positions writes none back (the sample stays as it is).
        let c = AnimatorController::starter();
        assert!(!c.to_ron().contains("position") && !c.to_ron().contains("graph"));
        let mut placed = c.clone();
        placed.states[1].position = Some(Vec2::new(240.0, -60.5));
        placed.graph.entry = Some(Vec2::new(-300.0, 0.0));
        let text = placed.to_ron();
        assert!(text.contains("position") && text.contains("entry"), "{text}");
        assert!(!text.contains("any_state:"), "unset nodes stay out: {text}");
        let back = AnimatorController::from_ron(&text).unwrap();
        assert_eq!(back, placed);
        assert_eq!(back.states[0].position, None);
        assert_eq!(back.graph.any_state, None);
    }

    #[test]
    fn conditions_check_their_parameter_type() {
        let f = AnimatorValue::Float(0.5);
        assert!(ConditionTest::Greater(0.1).passes(f) && !ConditionTest::Less(0.1).passes(f));
        assert!(ConditionTest::Equals(3.0).passes(AnimatorValue::Int(3)) && ConditionTest::NotEqual(2.0).passes(AnimatorValue::Int(3)));
        assert!(ConditionTest::IsTrue.passes(AnimatorValue::Bool(true)) && ConditionTest::IsFalse.passes(AnimatorValue::Bool(false)));
        assert!(ConditionTest::IsTrue.passes(AnimatorValue::Trigger(true)) && !ConditionTest::IsTrue.passes(AnimatorValue::Trigger(false)));
        // A test that doesn't fit the type never passes.
        assert!(!ConditionTest::Greater(0.0).passes(AnimatorValue::Bool(true)));
        assert!(!ConditionTest::IsTrue.passes(f));
        assert!(ConditionTest::Equals(0.0).fits(AnimatorValue::Int(0)) && !ConditionTest::Equals(0.0).fits(f));
        let c = AnimatorController::starter();
        let mut p = params(&c);
        let unknown = TransitionCondition { parameter: "Nope".into(), test: ConditionTest::IsTrue };
        assert!(!unknown.met(&p));
        assert!(p.set("Speed", AnimatorValue::Bool(true)).unwrap_err().contains("is a Float"));
        assert!(p.set("Sped", AnimatorValue::Float(1.0)).unwrap_err().contains("Speed (Float)"));
        p.set("Speed", AnimatorValue::Float(2.0)).unwrap();
        assert_eq!(p.get("Speed"), Some(AnimatorValue::Float(2.0)));
    }

    #[test]
    fn transitions_follow_parameters_and_triggers_are_used_up() {
        let c = AnimatorController::starter();
        let mut p = params(&c);
        let (mut m, enter) = AnimatorMachine::start(&c).unwrap();
        assert_eq!(enter, EnterState { state: 0, fade: 0.0 });
        assert_eq!(m.step(&c, &mut p, 0.2, 0.016), None, "Idle stays while Speed is 0");
        p.set("Speed", AnimatorValue::Float(3.0)).unwrap();
        assert_eq!(m.step(&c, &mut p, 0.3, 0.016), Some(EnterState { state: 1, fade: 0.15 }));
        assert_eq!(m.phase, AnimatorPhase::Crossfading { remaining: 0.15, transition: Some(0) });
        assert_eq!(m.transition_in_progress(), Some(0));
        // A trigger set during the crossfade waits for it to end, then wins (Any State first).
        p.set("Jump", AnimatorValue::Trigger(true)).unwrap();
        assert_eq!(m.step(&c, &mut p, 0.1, 0.1), None, "still blending");
        assert_eq!(m.step(&c, &mut p, 0.2, 0.1), Some(EnterState { state: 2, fade: 0.1 }));
        assert_eq!(p.get("Jump"), Some(AnimatorValue::Trigger(false)), "the transition used the trigger up");
        // Jump -> Idle needs Grounded and its exit time (0.3 of the clip, which doesn't loop).
        m.phase = AnimatorPhase::Playing;
        assert_eq!(m.step(&c, &mut p, 0.2, 0.016), None, "exit time not reached");
        p.set("Grounded", AnimatorValue::Bool(false)).unwrap();
        assert_eq!(m.step(&c, &mut p, 0.5, 0.016), None, "in the air");
        p.set("Grounded", AnimatorValue::Bool(true)).unwrap();
        assert_eq!(m.step(&c, &mut p, 0.5, 0.016).map(|e| e.state), Some(0));
    }

    #[test]
    fn any_state_does_not_restart_itself_unless_allowed() {
        let mut c = AnimatorController::starter();
        let mut p = params(&c);
        let mut m = AnimatorMachine { current: 2, phase: AnimatorPhase::Playing };
        p.set("Jump", AnimatorValue::Trigger(true)).unwrap();
        p.set("Grounded", AnimatorValue::Bool(false)).unwrap();
        assert_eq!(m.step(&c, &mut p, 0.1, 0.016), None, "already in Jump");
        assert_eq!(p.get("Jump"), Some(AnimatorValue::Trigger(true)), "an unused trigger stays set");
        c.transitions[2].can_transition_to_self = true;
        assert_eq!(m.step(&c, &mut p, 0.1, 0.016), Some(EnterState { state: 2, fade: 0.1 }));
    }

    #[test]
    fn exit_time_on_loops_and_single_clips() {
        assert!(!exit_time_reached(1.0, 0.99, false) && exit_time_reached(1.0, 1.0, false));
        assert!(exit_time_reached(0.75, 0.8, true));
        assert!(!exit_time_reached(0.75, 1.2, true), "a looping clip waits for that point of the next loop");
        assert!(exit_time_reached(0.75, 1.8, true));
        assert!(exit_time_reached(2.0, 2.1, true), "an exit time over 1 counts whole loops");
        // A transition with neither conditions nor an exit time is never taken.
        let mut c = AnimatorController::starter();
        c.transitions[0].conditions.clear();
        let mut p = params(&c);
        assert_eq!(c.pick_transition(0, 5.0, &p), None);
        assert!(c.problems().iter().any(|e| e.contains("never taken")));
        // Exit time alone is enough.
        c.transitions[0].exit_time = Some(1.0);
        assert_eq!(c.pick_transition(0, 0.5, &p), None);
        assert_eq!(c.pick_transition(0, 1.0, &p), Some(0));
        p.set("Speed", AnimatorValue::Float(1.0)).unwrap();
        assert_eq!(c.pick_transition(0, 1.0, &p), Some(0));
    }

    #[test]
    fn params_keep_values_that_still_fit() {
        let c = AnimatorController::starter();
        let mut early = AnimatorParams::default();
        early.set_unchecked("Speed", AnimatorValue::Float(4.0));
        early.set_unchecked("Grounded", AnimatorValue::Float(1.0));
        early.set_unchecked("Gone", AnimatorValue::Int(2));
        let p = AnimatorParams::for_controller(&c, &early);
        assert_eq!(p.get("Speed"), Some(AnimatorValue::Float(4.0)));
        assert_eq!(p.get("Grounded"), Some(AnimatorValue::Bool(true)), "another type: the default");
        assert_eq!(p.get("Gone"), None);
        assert_eq!(p.values.len(), 3);
    }

    #[test]
    fn the_sample_controller_is_the_starter() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sample_project/assets/animators/character.animator.ron");
        let text = std::fs::read_to_string(path).unwrap();
        assert_eq!(AnimatorController::from_ron(&text).unwrap(), AnimatorController::starter());
    }

    #[test]
    fn renames_follow_references_and_problems_are_named() {
        let mut c = AnimatorController::starter();
        c.rename_state("Idle", "Stand");
        assert_eq!(c.default_state, "Stand");
        assert_eq!(c.transitions[0].from, TransitionFrom::State("Stand".into()));
        assert_eq!(c.transitions[1].to, "Stand");
        c.rename_parameter("Speed", "MoveSpeed");
        assert_eq!(c.transitions[0].conditions[0].parameter, "MoveSpeed");
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        c.transitions[0].conditions[0].test = ConditionTest::IsTrue;
        c.transitions[1].to = "Nowhere".into();
        let problems = c.problems();
        assert!(problems.iter().any(|p| p.contains("can't be tested")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("no state 'Nowhere'")), "{problems:?}");
    }

    #[test]
    fn older_files_load_unchanged() {
        // The sample's Fox controller, written before layers, blend trees and events.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sample_project/assets/animators/fox.animator.ron");
        let c = AnimatorController::from_ron(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(c.layers.is_empty());
        assert_eq!(c.layer_count(), 1);
        assert!(c.states.iter().all(|s| s.blend_tree.is_none() && s.events.is_empty()));
        assert_eq!(c.states[1].motion(), StateMotion::Clip("Walk"));
        let text = c.to_ron();
        assert!(!text.contains("layers") && !text.contains("blend_tree") && !text.contains("events"), "{text}");
        assert_eq!(AnimatorController::from_ron(&text).unwrap(), c);
    }

    /// The demo: Walk / Run on a 1D tree, a head layer playing Survey.
    fn layered() -> AnimatorController {
        let mut c = AnimatorController::from_ron(
            r#"(
            parameters: [(name: "Speed", default: Float(0.0)), (name: "Look", default: Bool(false))],
            states: [
                (name: "Idle", clip: "models/Fox.glb#Survey"),
                (name: "Move", blend_tree: Some((parameter: "Speed", children: [
                    (motion: Clip("models/Fox.glb#Walk"), threshold: 0.5),
                    (motion: Clip("models/Fox.glb#Run"), threshold: 4.0),
                ])), events: [(time: 0.25, function: "Footstep", argument: String("left")), (time: 0.75, function: "Footstep")]),
            ],
            default_state: "Idle",
            transitions: [(from: State("Idle"), to: "Move", conditions: [(parameter: "Speed", test: Greater(0.1))])],
            layers: [(
                name: "Head",
                weight: 0.8,
                mask: "animators/fox_head.mask.ron",
                states: [(name: "Empty", clip: "models/Fox.glb#Walk"), (name: "Look", clip: "models/Fox.glb#Survey")],
                default_state: "Empty",
                transitions: [(from: AnyState, to: "Look", conditions: [(parameter: "Look", test: IsTrue)])],
            )],
        )"#,
        )
        .unwrap();
        c.states[0].position = Some(Vec2::new(10.0, 20.0));
        c
    }

    #[test]
    fn layers_blend_trees_and_events_round_trip() {
        let c = layered();
        assert_eq!(AnimatorController::from_ron(&c.to_ron()).unwrap(), c);
        assert_eq!(c.layers[0].blending, LayerBlending::Override);
        assert_eq!(c.layers[0].weight, 0.8);
        assert_eq!(c.layer_count(), 2);
        assert_eq!(c.layer_name(1), Some("Head"));
        assert_eq!(c.layer_index("Head"), Some(1));
        assert_eq!(c.layer_index(BASE_LAYER), Some(0));
        assert_eq!(c.masks(), vec!["animators/fox_head.mask.ron"]);
        assert_eq!(c.all_clips(), vec!["models/Fox.glb#Survey", "models/Fox.glb#Walk", "models/Fox.glb#Run"]);
        assert_eq!(c.states[1].events[0].argument, EventArgument::String("left".into()));
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        // A layer missing its weight gets 1 (Unity's new layer has 0, but 1 is what one adds a layer for).
        let l: AnimatorLayer = ron::from_str(r#"(name: "Arms")"#).unwrap();
        assert_eq!(l.weight, 1.0);
        // Blend tree weights through the live parameters.
        let mut p = params(&c);
        p.set("Speed", AnimatorValue::Float(2.25)).unwrap();
        let w = c.states[1].leaf_weights(&p);
        assert!((w[0] - 0.5).abs() < 1e-5 && (w[1] - 0.5).abs() < 1e-5, "{w:?}");
        assert_eq!(c.states[0].leaf_weights(&p), vec![1.0]);
        assert_eq!(p.float("Look"), 0.0);
        assert_eq!(p.float("Nope"), 0.0);
    }

    #[test]
    fn each_layer_runs_its_own_machine() {
        let c = layered();
        let mut p = params(&c);
        let head = c.layer_view(1).unwrap();
        let (mut m, enter) = AnimatorMachine::start(head).unwrap();
        assert_eq!(enter.state, 0);
        assert_eq!(m.step(head, &mut p, 0.1, 0.016), None);
        p.set("Look", AnimatorValue::Bool(true)).unwrap();
        assert_eq!(m.step(head, &mut p, 0.1, 0.016).map(|e| e.state), Some(1));
        // The base layer is not touched by the head's transitions.
        let (base, _) = AnimatorMachine::start(&c).unwrap();
        assert_eq!(base.current, 0);
        assert!(c.layer_view(2).is_none());
    }

    #[test]
    fn the_fox_blend_demo_loads() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sample_project/assets/animators");
        let c = AnimatorController::from_ron(&std::fs::read_to_string(dir.join("fox_blend.animator.ron")).unwrap()).unwrap();
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        assert_eq!(c.layers[0].mask, "animators/fox_head.mask.ron");
        assert!(matches!(c.states[1].motion(), StateMotion::Tree(t) if t.children.len() == 2));
        assert_eq!(c.states[1].events.len(), 2);
        let m = AvatarMask::from_ron(&std::fs::read_to_string(dir.join("fox_head.mask.ron")).unwrap()).unwrap();
        assert!(m.includes("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04/b_Head_05"));
        assert!(!m.includes("root/_rootJoint/b_Root_00/b_Hip_01/b_LeftLeg01_015"));
    }

    /// The root-motion sample (models/RootMotionDummy.glb, made by
    /// tools/blender/root_motion_dummy.py): Idle <-> Walk on Speed, a
    /// TurnLeft trigger from any state that goes back to Idle when played.
    #[test]
    fn the_root_motion_demo_loads() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sample_project/assets/animators");
        let c = AnimatorController::from_ron(&std::fs::read_to_string(dir.join("root_motion_dummy.animator.ron")).unwrap()).unwrap();
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        let names: Vec<&str> = c.states.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Idle", "Walk", "TurnLeft"]);
        assert!(c.states.iter().all(|s| s.clip.starts_with("models/RootMotionDummy.glb#")));
        assert!(!c.states[2].looped);
        assert_eq!(c.transitions[3].exit_time, Some(1.0));
        assert!(c.transitions[3].conditions.is_empty());
    }

    #[test]
    fn layers_are_edited_as_controllers_of_their_own() {
        let mut c = layered();
        let mut head = c.layer_controller(1).unwrap();
        assert_eq!(head.states.len(), 2);
        assert_eq!(head.parameters, c.parameters, "the parameters are shared");
        head.rename_state("Look", "Glance");
        head.parameters.push(AnimatorParameter { name: "Aim".into(), default: AnimatorValue::Float(0.0) });
        c.set_layer_from(1, head);
        assert_eq!(c.layers[0].states[1].name, "Glance");
        assert_eq!(c.layers[0].transitions[0].to, "Glance");
        assert_eq!(c.states.len(), 2, "the Base Layer keeps its states");
        assert!(c.parameter("Aim").is_some());
        let base = c.layer_controller(0).unwrap();
        assert_eq!(base.states, c.states);
        assert!(base.layers.is_empty());
        // Renaming a parameter follows it into blend trees.
        c.rename_parameter("Speed", "MoveSpeed");
        assert_eq!(c.states[1].blend_tree.as_ref().unwrap().parameter, "MoveSpeed");
        // Layer problems name the layer.
        c.layers[0].default_state = "Nope".into();
        c.layers[0].mask = "head.txt".into();
        c.states[1].events[1].function.clear();
        let problems = c.problems();
        assert!(problems.iter().any(|p| p.starts_with("Layer 'Head': The default state 'Nope'")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("not an Avatar Mask")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("event 2 has no function name")), "{problems:?}");
        c.layers.push(AnimatorLayer { name: "Head".into(), ..default() });
        assert!(c.problems().iter().any(|p| p.contains("Two layers are named 'Head'")));
    }
}
