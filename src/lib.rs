//! Ridge: a terminal for coding agents.

pub mod agent;
pub mod app;
pub mod chrome;
pub mod cli;
pub mod events;
pub mod git;
mod images;
mod output;
#[cfg(unix)]
pub mod hook_server;
pub mod menu;
pub mod input;
pub mod pane;
pub mod platform;
pub mod procinfo;
pub mod render;
pub mod shell;
pub mod splits;
pub mod tabs;
pub mod theme;
mod updates;
pub mod window;
