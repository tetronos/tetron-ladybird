// Low-level terminal drawing kept from tetron-browser (Carbonyl): a cell holds
// either a text grapheme or four sampled page colors that `quad` turns into a
// Unicode quadrant block; `painter` writes changed cells as escape sequences.
mod cell;
pub mod kitty;
mod painter;
mod quad;
mod xterm;

pub use cell::*;
pub use painter::*;
pub use quad::*;
