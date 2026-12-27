//! PSS/E power flow data: `.raw` files of versions 32, 33 and 35, and `.rawx`
//! files, which are version 35 as JSON.
//!
//! [`parse`] reads the records as written; [`map`] turns them into a CGMES
//! model, by the rules its documentation gives, and [`sequence`] adds what a
//! `.seq` file beside it has.

pub mod dc;
pub mod dynamics;
pub mod map;
pub mod motor;
pub mod parse;
mod rawx;
pub mod sequence;

pub use dynamics::Dynamics;
pub use parse::{Case, PsseError};
pub use sequence::Sequence;
