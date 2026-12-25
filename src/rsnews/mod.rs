//! Library modules. Layout: all library code lives under `src/rsnews/`
//! (`src/lib.rs` is a thin root re-exporting this module's surface, and
//! `src/main.rs` / `src/bin/rsnews_mcp.rs` are the binary crates).
//! See the crate-root docs for the layering rule.

pub mod api;
pub mod cache;
pub mod config;
pub mod error;
pub mod export;
pub mod extract;
pub mod fetch;
pub mod feeds;
pub mod html;
pub mod http;
pub mod model;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod process;
#[cfg(feature = "tui")]
pub mod ui;
pub mod util;
