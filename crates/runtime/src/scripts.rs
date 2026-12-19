//! Functions a project's game code registers by attribute (`#[system(Update)]`,
//! `#[observer]`, `#[scene_gizmos]`, see `engine_macros`), so a script is one
//! file without a plugin of its own.
//!
//! Each attribute leaves one [`ScriptRegistration`] in the program (collected
//! with `inventory`, as Bevy's `reflect_auto_register` collects reflected
//! types). [`register_scripts`] adds them all to the app; the engine calls it
//! right after the project's own `plugin` function, inside
//! [`GameAppExt::add_game_plugins`](crate::GameAppExt::add_game_plugins), so
//! they are game systems like any other (per-frame ones wait for Play).

use bevy::prelude::*;

/// What the attributes wrap a script's function in, so a panic in it is an
/// error in the Console instead of the end of the program.
pub use crate::script_guard::{guarded, guarded_observer, guarded_with_input};

/// What an attribute registered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptKind {
    /// `#[system(Schedule)]`.
    System,
    /// `#[observer]`.
    Observer,
    /// `#[scene_gizmos]`.
    SceneGizmos,
    /// `#[ui_callback]`: a one-shot system the UI's event lists call by name
    /// (`editor_game_ui::callbacks`); the Inspector's function picker lists
    /// these by name.
    UiCallback,
}

/// One function registered by attribute.
pub struct ScriptRegistration {
    pub kind: ScriptKind,
    /// The function's name.
    pub name: &'static str,
    /// The module it is in (`my_game::spinner`).
    pub module: &'static str,
    /// Its source file, as rustc names it (relative to the package).
    pub file: &'static str,
    pub line: u32,
    /// Adds the function to the app.
    pub register: fn(&mut App),
}

inventory::collect!(ScriptRegistration);

fn address(registration: &ScriptRegistration) -> usize {
    std::ptr::from_ref(registration) as usize
}

/// Which copy of this crate's list of registrations the caller has: the
/// address of something that exists once per copy of the crate.
#[inline(never)]
pub fn registry_mark() -> usize {
    static MARK: u8 = 0;
    std::ptr::from_ref(&MARK) as usize
}

/// Every function registered by attribute that is in the process now, by
/// address. Taken before and after a game library is brought in, the
/// difference is that library's own.
pub fn registrations() -> Vec<usize> {
    inventory::iter::<ScriptRegistration>.into_iter().map(address).collect()
}

/// The functions registered by attribute, for the editor's lists.
#[derive(Resource, Default, Clone, Debug)]
pub struct RegisteredScripts(pub Vec<RegisteredScript>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredScript {
    pub kind: ScriptKind,
    pub name: String,
    pub module: String,
    pub file: String,
    pub line: u32,
}

/// Add every function registered by attribute to the app (a plugin function:
/// `app.add_game_plugins((my_game::plugin, register_scripts))`). In the order
/// of their module and name, so two runs build the same schedules.
///
/// While the editor loads a game library into its running app
/// ([`LoadingGameLibrary`](crate::game_code::LoadingGameLibrary)) only that
/// library's functions are added: the registrations of every library loaded
/// before it are still in the process, and their code is the old one.
pub fn register_scripts(app: &mut App) {
    let only: Option<std::collections::HashSet<usize>> = app
        .world()
        .get_resource::<crate::game_code::LoadingGameLibrary>()
        .filter(|loading| loading.registry == registry_mark())
        .map(|loading| loading.scripts.iter().copied().collect());
    let mut all: Vec<&ScriptRegistration> = inventory::iter::<ScriptRegistration>
        .into_iter()
        .filter(|r| only.as_ref().is_none_or(|only| only.contains(&address(r))))
        .collect();
    all.sort_by_key(|r| (r.module, r.name, r.line));
    let mut list = app.world_mut().remove_resource::<RegisteredScripts>().unwrap_or_default();
    for r in all {
        (r.register)(app);
        list.0.push(RegisteredScript {
            kind: r.kind,
            name: r.name.to_string(),
            module: r.module.to_string(),
            file: r.file.to_string(),
            line: r.line,
        });
    }
    if !list.0.is_empty() {
        info!("game code: {} functions registered by attribute", list.0.len());
    }
    app.insert_resource(list);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Ran(Vec<&'static str>);

    fn second(mut ran: ResMut<Ran>) {
        ran.0.push("second");
    }

    fn first(mut ran: ResMut<Ran>) {
        ran.0.push("first");
    }

    // What `#[system(Update, after = first)]` and `#[system(Update)]` expand to.
    inventory::submit! {
        ScriptRegistration {
            kind: ScriptKind::System,
            name: "second",
            module: module_path!(),
            file: file!(),
            line: line!(),
            register: |app: &mut App| {
                app.add_systems(Update, second.after(first));
            },
        }
    }
    inventory::submit! {
        ScriptRegistration {
            kind: ScriptKind::System,
            name: "first",
            module: module_path!(),
            file: file!(),
            line: line!(),
            register: |app: &mut App| {
                app.add_systems(Update, first);
            },
        }
    }

    #[test]
    fn registered_functions_join_the_app() {
        let mut app = App::new();
        app.init_resource::<Ran>().add_plugins(register_scripts);
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, ["first", "second"], "both ran, in the order asked for");
        let list = &app.world().resource::<RegisteredScripts>().0;
        let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["first", "second"], "listed by module and name");
        assert!(list[0].file.ends_with("scripts.rs") && list[0].line > 0);
    }
}
