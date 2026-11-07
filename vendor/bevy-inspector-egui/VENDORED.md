# bevy-inspector-egui 0.37.0 (vendored)

The crates.io release, copied unchanged except for one Bevy Engine Editor
patch: field and enum variant names show as Unity shows them ("Normal
Color", "Upper Left"), with the code name on hover (`src/pretty.rs`, the
`crate::pretty::name` calls in `src/reflect_inspector/mod.rs`).

Used through `[patch.crates-io]` in the workspace Cargo.toml. To update:
copy the new release over this folder and re-apply the patch.
License: MIT OR Apache-2.0 (see Cargo.toml).
