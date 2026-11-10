//! Attributes that register a function of a project's game code by
//! themselves, so a script is one file: its components, and its systems
//! marked with the schedule they run in. Use them through `engine::prelude`.
//!
//! ```ignore
//! #[system(Update)]
//! fn spin(time: Res<Time>, mut spinners: Query<(&Spinner, &mut Transform)>) { /* … */ }
//!
//! #[system(Update, after = spin, run_if = resource_exists::<Score>)]
//! fn count(/* … */) {}
//!
//! #[observer]
//! fn on_pickup(event: On<PickedUp>, mut score: ResMut<Score>) { /* … */ }
//!
//! #[scene_gizmos]
//! fn draw_range(mut gizmos: Gizmos<SceneGizmos>, turrets: Query<(&Turret, &GlobalTransform)>) { /* … */ }
//!
//! #[ui_callback]
//! fn start_game(call: In<UiCallArgs>, mut next: ResMut<NextState<Screen>>) { /* … */ }
//! ```
//!
//! Each expands to the function unchanged plus one `engine::scripts::ScriptRegistration`
//! (collected with `inventory`, as Bevy's `reflect_auto_register` collects types). The engine
//! applies them after the project's `plugin` function, so sets and resources configured there
//! exist. Ordering between systems is still Bevy's: `after` / `before` / `in_set` / `run_if`
//! here, or `add_systems` in the plugin function for anything larger (chains, tuples).

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{Expr, Ident, ItemFn, Token, parse_macro_input};

/// `Schedule` and then `key = value` pairs.
struct SystemArgs {
    schedule: Expr,
    configs: Vec<(Ident, Expr)>,
}

/// The `IntoScheduleConfigs` methods `#[system]` accepts as `key = value`.
const CONFIG_KEYS: [&str; 6] = ["after", "before", "in_set", "run_if", "ambiguous_with", "distributive_run_if"];

impl Parse for SystemArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.is_empty() {
            return Err(input.error("name the schedule the system runs in, e.g. #[system(Update)]"));
        }
        let schedule: Expr = input.parse()?;
        let mut configs = Vec::new();
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            if input.is_empty() {
                break;
            }
            let key: Ident = input.parse()?;
            if !CONFIG_KEYS.contains(&key.to_string().as_str()) {
                return Err(syn::Error::new(
                    key.span(),
                    format!("unknown option `{key}`: use one of {} (or add_systems in the plugin function)", CONFIG_KEYS.join(", ")),
                ));
            }
            input.parse::<Token![=]>()?;
            configs.push((key, input.parse()?));
        }
        Ok(Self { schedule, configs })
    }
}

/// The function, followed by its registration. `kind` is a `ScriptKind`
/// variant; `register` is the statement that adds `name` to `app`.
fn registered(function: &ItemFn, kind: &str, register: TokenStream2) -> TokenStream {
    if let Some(receiver) = function.sig.receiver() {
        return syn::Error::new_spanned(receiver, "a method can't be registered: move the system out of the impl block")
            .to_compile_error()
            .into();
    }
    let name = &function.sig.ident;
    let kind = Ident::new(kind, name.span());
    quote! {
        #function

        ::engine::inventory::submit! {
            ::engine::scripts::ScriptRegistration {
                kind: ::engine::scripts::ScriptKind::#kind,
                name: ::core::stringify!(#name),
                module: ::core::module_path!(),
                file: ::core::file!(),
                line: ::core::line!(),
                register: |app: &mut ::engine::bevy::app::App| {
                    #register
                },
            }
        }
    }
    .into()
}

/// A system of the game: `#[system(Update)]`, `#[system(FixedUpdate, after = other)]`,
/// `#[system(OnEnter(Level::Boss))]`. Options are Bevy's `after`, `before`, `in_set`,
/// `run_if`, `ambiguous_with`, `distributive_run_if`. In the editor the per-frame
/// schedules run only while playing, like every system of the game.
#[proc_macro_attribute]
pub fn system(args: TokenStream, item: TokenStream) -> TokenStream {
    let SystemArgs { schedule, configs } = parse_macro_input!(args as SystemArgs);
    let function = parse_macro_input!(item as ItemFn);
    let name = &function.sig.ident;
    let (keys, values): (Vec<_>, Vec<_>) = configs.into_iter().unzip();
    registered(
        &function,
        "System",
        quote! {
            use ::engine::bevy::ecs::schedule::IntoScheduleConfigs as _;
            app.add_systems(#schedule, ::engine::scripts::guarded(#name) #(.#keys(#values))*);
        },
    )
}

/// A global observer of the game (`fn on_hit(event: On<Hit>, …)`): `app.add_observer`.
/// Observers run while editing too (Bevy has no schedule for them); return early
/// unless `engine::prelude::game_is_running` holds when that matters.
#[proc_macro_attribute]
pub fn observer(args: TokenStream, item: TokenStream) -> TokenStream {
    if !args.is_empty() {
        return syn::Error::new(proc_macro2::Span::call_site(), "#[observer] takes no arguments").to_compile_error().into();
    }
    let function = parse_macro_input!(item as ItemFn);
    let name = &function.sig.ident;
    registered(&function, "Observer", quote! { app.add_observer(::engine::scripts::guarded_observer(#name)); })
}

/// A function the UI's event lists call by name (Unity's UnityEvent method):
/// listed in the Inspector's On Click / On Value Changed / On End Edit
/// function picker. A Bevy system whose first parameter is the call,
/// `In<UiCallArgs>` (the control, the object the entry names, the value):
///
/// ```ignore
/// #[ui_callback]
/// fn start_game(call: In<UiCallArgs>, mut next: ResMut<NextState<Screen>>) {
///     next.set(Screen::Playing);
/// }
/// ```
///
/// Registered once at start-up as a one-shot system
/// (`app.add_ui_callback(name, f)`), run when a list entry names it.
#[proc_macro_attribute]
pub fn ui_callback(args: TokenStream, item: TokenStream) -> TokenStream {
    if !args.is_empty() {
        return syn::Error::new(proc_macro2::Span::call_site(), "#[ui_callback] takes no arguments").to_compile_error().into();
    }
    let function = parse_macro_input!(item as ItemFn);
    if let Some(error) = ui_callback_input_error(&function) {
        return error.to_compile_error().into();
    }
    let name = &function.sig.ident;
    registered(
        &function,
        "UiCallback",
        quote! {
            use ::engine::ui::UiCallbackAppExt as _;
            app.add_ui_callback(::core::stringify!(#name), #name);
        },
    )
}

/// A `#[ui_callback]` must take the call first (`call: In<UiCallArgs>`);
/// said at the function instead of as Bevy's long trait error.
fn ui_callback_input_error(function: &ItemFn) -> Option<syn::Error> {
    let first = function.sig.inputs.first();
    let takes_call = match first {
        Some(syn::FnArg::Typed(arg)) => match &*arg.ty {
            syn::Type::Path(p) => p.path.segments.last().is_some_and(|s| s.ident == "In"),
            _ => false,
        },
        _ => false,
    };
    if takes_call {
        return None;
    }
    let message = "a #[ui_callback] takes the call first: fn name(call: In<UiCallArgs>, /* other system parameters */)";
    Some(match first {
        Some(arg) => syn::Error::new_spanned(arg, message),
        None => syn::Error::new_spanned(&function.sig, message),
    })
}

/// A system that draws `Gizmos<SceneGizmos>` in the Scene view while editing
/// (Unity's `OnDrawGizmos`): `app.add_scene_gizmos`. Not drawn in the built game.
#[proc_macro_attribute]
pub fn scene_gizmos(args: TokenStream, item: TokenStream) -> TokenStream {
    if !args.is_empty() {
        return syn::Error::new(proc_macro2::Span::call_site(), "#[scene_gizmos] takes no arguments").to_compile_error().into();
    }
    let function = parse_macro_input!(item as ItemFn);
    let name = &function.sig.ident;
    registered(
        &function,
        "SceneGizmos",
        quote! {
            use ::engine::runtime::GameAppExt as _;
            app.add_scene_gizmos(::engine::scripts::guarded(#name));
        },
    )
}
