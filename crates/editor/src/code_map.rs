//! Code Map: a game's architecture read from its source.
//!
//! Every `add_systems` / `add_observer` / `add_plugins` call in the indexed
//! code, grouped by the plugin (or fn) that makes it, with each system's
//! schedule, its definition and the data its signature reads, writes or
//! filters by (`type_uses::signature_uses`). Built once per index generation.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;

use crate::source_index::{SourceIndex, Symbol, SymbolKind};
use crate::type_uses::{self, Access};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GroupKind {
    /// `impl Plugin for X` (its `build`).
    Plugin,
    /// Any other fn that registers systems (`fn plugin(app: &mut App)`, `main`, helpers).
    Function,
    /// Registrations outside any fn the index knows.
    File,
}

/// A source location: (file index, 1-based line).
pub type Loc = (u32, u32);

#[derive(Clone, Debug)]
pub struct MapSystem {
    /// The system as registered (`player::move_player`).
    pub name: String,
    /// `Update`, `FixedUpdate`, `OnEnter(Screen::Title)`, or `observer`.
    pub schedule: String,
    /// The `add_systems` call.
    pub registered: Loc,
    /// The fn definition, when the index has it.
    pub def: Option<Loc>,
    /// The definition's module (`my_game::player`), to match running system names.
    pub module: String,
    pub types: Vec<(String, Access)>,
    pub commands: bool,
    pub world: bool,
}

#[derive(Clone, Debug)]
pub struct MapGroup {
    pub name: String,
    pub kind: GroupKind,
    pub at: Loc,
    pub doc: String,
    pub systems: Vec<MapSystem>,
    /// `add_plugins(..)` made here: (name as written, location).
    pub plugins: Vec<(String, Loc)>,
}

#[derive(Debug, Default)]
pub struct CodeMap {
    pub generation: u64,
    pub groups: Vec<MapGroup>,
    pub system_count: usize,
    pub build_ms: f32,
}

impl CodeMap {
    /// The group a written plugin path (`HudPlugin`, `crate::hud::plugin`) refers to.
    pub fn find_group(&self, written: &str) -> Option<usize> {
        let path = written.split('(').next().unwrap_or(written).trim();
        let clean: Vec<&str> = path.split("::").filter(|p| !matches!(*p, "crate" | "self" | "super")).collect();
        let last = *clean.last()?;
        self.groups.iter().position(|g| match g.kind {
            GroupKind::Plugin => g.name == last,
            GroupKind::Function => {
                let segs: Vec<&str> = g.name.split("::").collect();
                segs.ends_with(&clean)
            }
            GroupKind::File => false,
        })
    }
}

fn crate_of(module: &str) -> &str {
    module.split("::").next().unwrap_or("")
}

/// The fn a registration names. The written module path (`model_view::turn`)
/// must agree with the candidate's module (or its impl type, for
/// `Type::method`); among those, prefer the registration's file, then its
/// module, then its crate. (`SourceIndex::find_fn` falls back to any fn of
/// that name, which in a big workspace is often another crate's.)
fn resolve_system<'a>(reg: &Symbol, by_name: &HashMap<&str, Vec<&'a Symbol>>) -> Option<&'a Symbol> {
    let path = reg.detail.split('<').next().unwrap_or(&reg.detail);
    let segs: Vec<&str> =
        path.split("::").map(str::trim).filter(|s| !s.is_empty() && !matches!(*s, "crate" | "self" | "super" | "Self")).collect();
    let (&name, written) = segs.split_last()?;
    by_name
        .get(name)?
        .iter()
        .filter(|c| {
            written.is_empty() || {
                let module: Vec<&str> = c.module.split("::").collect();
                module.ends_with(written) || written.last().is_some_and(|w| c.container == *w)
            }
        })
        .max_by_key(|c| {
            (c.file == reg.file) as u8 * 4 + (c.module == reg.module) as u8 * 2 + (crate_of(&c.module) == crate_of(&reg.module)) as u8
        })
        .copied()
}

pub fn build(index: &SourceIndex) -> CodeMap {
    let started = std::time::Instant::now();
    let mut fns: HashMap<u32, Vec<&Symbol>> = HashMap::new();
    let mut fns_by_name: HashMap<&str, Vec<&Symbol>> = HashMap::new();
    let mut plugins: HashMap<&str, &Symbol> = HashMap::new();
    for s in &index.symbols {
        match s.kind {
            SymbolKind::Fn => {
                fns.entry(s.file).or_default().push(s);
                fns_by_name.entry(s.name.as_str()).or_default().push(s);
            }
            SymbolKind::Plugin => {
                plugins.entry(s.name.as_str()).or_insert(s);
            }
            _ => {}
        }
    }
    for list in fns.values_mut() {
        list.sort_by_key(|s| s.line);
    }
    let mut texts: HashMap<u32, Option<String>> = HashMap::new();
    let mut groups: Vec<MapGroup> = Vec::new();
    let mut by_key: HashMap<(GroupKind, String, Loc), usize> = HashMap::new();
    let mut regs: Vec<&Symbol> =
        index.symbols.iter().filter(|s| matches!(s.kind, SymbolKind::SystemReg | SymbolKind::PluginReg)).collect();
    regs.sort_by_key(|s| (s.file, s.line));
    for reg in regs {
        let enclosing = fns.get(&reg.file).and_then(|list| {
            let n = list.partition_point(|f| f.line <= reg.line);
            n.checked_sub(1).map(|i| list[i])
        });
        let (kind, name, at, doc) = match enclosing {
            Some(f) if f.name == "build" && !f.container.is_empty() => match plugins.get(f.container.as_str()) {
                Some(p) => (GroupKind::Plugin, p.name.clone(), (p.file, p.line), p.doc.clone()),
                None => (GroupKind::Function, format!("{}::build", f.container), (f.file, f.line), f.doc.clone()),
            },
            Some(f) => {
                let name = if f.container.is_empty() { format!("{}::{}", f.module, f.name) } else { f.display_name() };
                (GroupKind::Function, name, (f.file, f.line), f.doc.clone())
            }
            None => (GroupKind::File, index.files[reg.file as usize].rel.clone(), (reg.file, 1), String::new()),
        };
        let gi = *by_key.entry((kind, name.clone(), at)).or_insert_with(|| {
            groups.push(MapGroup { name, kind, at, doc, systems: Vec::new(), plugins: Vec::new() });
            groups.len() - 1
        });
        if reg.kind == SymbolKind::PluginReg {
            groups[gi].plugins.push((reg.detail.clone(), (reg.file, reg.line)));
            continue;
        }
        let def = resolve_system(reg, &fns_by_name);
        let uses = def.and_then(|d| {
            let text = texts
                .entry(d.file)
                .or_insert_with(|| std::fs::read_to_string(&index.files[d.file as usize].path).ok())
                .as_deref()?;
            let lines: Vec<&str> = text.lines().collect();
            type_uses::signature_uses(&lines, (d.line as usize).saturating_sub(1))
        });
        let uses = uses.unwrap_or_default();
        groups[gi].systems.push(MapSystem {
            name: reg.detail.clone(),
            schedule: reg.container.clone(),
            registered: (reg.file, reg.line),
            def: def.map(|d| (d.file, d.line)),
            module: def.map(|d| d.module.clone()).unwrap_or_default(),
            types: uses.types,
            commands: uses.commands,
            world: uses.world,
        });
    }
    // Plugins first, then fns, then loose files; each in source order.
    groups.sort_by(|a, b| {
        let rank = |k: GroupKind| match k {
            GroupKind::Plugin => 0,
            GroupKind::Function => 1,
            GroupKind::File => 2,
        };
        (rank(a.kind), &index.files[a.at.0 as usize].rel, a.at.1).cmp(&(rank(b.kind), &index.files[b.at.0 as usize].rel, b.at.1))
    });
    let system_count = groups.iter().map(|g| g.systems.len()).sum();
    CodeMap { generation: index.generation, groups, system_count, build_ms: started.elapsed().as_secs_f32() * 1000.0 }
}

/// The map for the current index, rebuilt when the index changes.
#[derive(Resource, Default)]
pub struct CodeMapCache(Option<Arc<CodeMap>>);

pub fn get(world: &mut World, index: &SourceIndex) -> Arc<CodeMap> {
    let mut cache = world.get_resource_or_insert_with(CodeMapCache::default);
    if let Some(map) = &cache.0
        && map.generation == index.generation
    {
        return map.clone();
    }
    let map = Arc::new(build(index));
    cache.0 = Some(map.clone());
    map
}

/// Running system names (generics stripped) from the Systems tab's schedule capture.
pub fn running_systems(world: &World) -> std::collections::HashSet<String> {
    let Some(info) = world.get_resource::<crate::ui::world_panels::ScheduleInfo>() else { return Default::default() };
    info.schedules.values().flatten().map(|n| n.split('<').next().unwrap_or(n).to_string()).collect()
}

impl MapSystem {
    /// Whether a system with this definition runs now (`module::name` in a schedule).
    pub fn is_running(&self, running: &std::collections::HashSet<String>) -> bool {
        let last = self.name.rsplit("::").next().unwrap_or(&self.name);
        let last = last.split('<').next().unwrap_or(last);
        !self.module.is_empty() && running.contains(&format!("{}::{last}", self.module))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_systems_by_plugin_with_their_data() {
        let dir = std::env::temp_dir().join(format!("code_map_test_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(
            dir.join("src/lib.rs"),
            r#"
pub struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_player)
            .add_systems(Update, (move_player, hud::show_score).chain())
            .add_observer(on_hit)
            .add_plugins(hud::plugin);
    }
}

fn spawn_player(mut commands: Commands) {}
fn move_player(time: Res<Time>, mut q: Query<&mut Transform, With<Player>>) {}
fn on_hit(trigger: On<Hit>, mut score: ResMut<Score>) {}

pub mod hud {
    pub fn plugin(app: &mut App) {
        app.add_systems(PostUpdate, show_score);
    }
    pub fn show_score(score: Res<Score>) {}
}

pub mod other {
    pub fn show_score() {}
    pub fn move_player() {}
}
"#,
        )
        .unwrap();
        let index = SourceIndex::build(std::slice::from_ref(&dir));
        let map = build(&index);
        let names: Vec<&str> = map.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(map.groups[0].kind, GroupKind::Plugin);
        assert_eq!(map.groups[0].name, "PlayerPlugin", "{names:?}");
        let player = &map.groups[0];
        let sys = |n: &str| player.systems.iter().find(|s| s.name == n).unwrap_or_else(|| panic!("{n} in {:?}", player.systems));
        assert_eq!(sys("spawn_player").schedule, "Startup");
        assert!(sys("spawn_player").commands);
        assert_eq!(sys("move_player").types, vec![("Time".into(), Access::Read), ("Transform".into(), Access::Write), ("Player".into(), Access::Filter)]);
        assert_eq!(sys("on_hit").schedule, "observer");
        assert_eq!(sys("on_hit").types, vec![("Hit".into(), Access::Read), ("Score".into(), Access::Write)]);
        assert_eq!(sys("hud::show_score").types, vec![("Score".into(), Access::Read)]);
        assert_eq!(index.symbols.iter().filter(|s| s.name == "show_score" && s.kind == SymbolKind::Fn).count(), 2);
        assert!(!sys("move_player").types.is_empty(), "bare name: the same file's fn, not other::move_player");
        assert_eq!(player.plugins.len(), 1);
        // The fn-style plugin is its own group, found from the add_plugins path.
        let hud = map.find_group(&player.plugins[0].0).expect("hud::plugin group");
        assert_eq!(map.groups[hud].kind, GroupKind::Function);
        assert_eq!(map.groups[hud].systems[0].schedule, "PostUpdate");
        assert_eq!(map.system_count, 5);
        let _ = std::fs::remove_file(dir.join("src/lib.rs"));
        let _ = std::fs::remove_file(dir.join("Cargo.toml"));
        let _ = std::fs::remove_dir(dir.join("src"));
        let _ = std::fs::remove_dir(&dir);
    }
}
