//! tetron-ladybird terminal UI: everything that touches the terminal, nothing
//! that touches the browser engine. The engine adapter (../frontend) drives it
//! through the C ABI in `abi` (tetron_ui.h).
pub mod abi;
pub mod app;
pub mod bookmarks;
pub mod dialog;
mod dump;
pub mod files;
pub mod find;
pub mod gfx;
pub mod images;
pub mod input;
pub mod links;
pub mod menu;
pub mod output;
pub mod pager;
pub mod profile;
pub mod screen;
pub mod share;
pub mod suggest;
pub mod term;

mod utils;
