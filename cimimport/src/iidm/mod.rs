//! IIDM, the network model of PowSyBl in its XML form (`.xiidm`, `.iidm`)
//! and its JSON form (`.jiidm`), as CGMES models.

pub mod branches;
pub mod dc;
pub mod extensions;
pub mod injections;
pub mod json;
pub mod map;
pub mod parse;

pub use parse::IidmError;
