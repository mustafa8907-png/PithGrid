//! PithGrid terminal client. The modules stay private; [`entry`] is the
//! executable body shared by the `pithgrid` and `pith` binaries.

mod app;
mod cli;
mod input;
mod markdown;
mod providers;
mod terminal;
mod ui;
mod update;

pub use cli::entry;
