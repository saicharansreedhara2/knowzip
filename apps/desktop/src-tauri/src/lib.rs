//! KnowZIP desktop app. `core` holds all behaviour (and is tested without a
//! GUI); `commands` exposes it to the web UI.

#![forbid(unsafe_code)]

mod commands;
pub mod cli_install;
pub mod finder_action;
pub mod core;
pub mod dto;
pub mod settings;

pub use commands::run;
