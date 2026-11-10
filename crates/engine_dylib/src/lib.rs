//! The engine without Bevy as a dynamic library (see this crate's manifest for
//! why). The imports force the crates, and everything they depend on, into
//! the library; nothing else belongs here.
#![allow(unused_imports)]
use editor_app as _;
use engine_bevy as _;
use player as _;
