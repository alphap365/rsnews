//! Helpers: URLs, text, dates.
//!
//! These mirror the semantics of `urllib.parse`, `textutil.py` and
//! `dates.py` in the Python package so the Rust port produces the same
//! dedupe keys and sort order.

pub mod dates;
pub mod text;
pub mod url;
pub mod user_agents;
