//! DGS files, DIgSILENT PowerFactory's exchange format, as CGMES models.

pub mod dc;
pub mod injections;
pub mod lines;
pub mod map;
pub mod parse;
pub mod pictures;
pub mod transformers;

pub use parse::DgsError;
