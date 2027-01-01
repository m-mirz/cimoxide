//! The class registries the decoder resolves elements against, one for each version of CGMES.
//!
//! Built from the families' schemas — the generated ones, or tables read
//! from RDFS at runtime (see [`crate::schema_source`]) — and, for CGMES 3.0, the
//! classes of [`crate::phases`]. Every registry has NC's classes beside those of its version.
//!
//! The versions share their class names, so a name alone does not tell what a class is. A
//! file's namespaces say which registry it is read with, and its dataset keeps that
//! ([`crate::CimDataset::registry`]). Code that has a dataset asks there; [`type_registry`] is for
//! code that makes a model, which is CGMES 3.0.

use std::sync::OnceLock;

pub use crate::base::TypeRegistry;
use crate::base::{ClassDef, Schema};

/// A version of CGMES.
#[derive(Debug, PartialEq, Eq)]
pub struct Version {
    /// The id of its profile family, which its tables are named by.
    pub family: &'static str,
    /// As people write it.
    pub name: &'static str,
    /// The namespace of its classes.
    pub namespace: &'static str,
}

/// CGMES 3.0: the version of what cimoxide makes, and of data that does not say its own.
pub static CGMES_3: Version = Version {
    family: "cgmes",
    name: "3.0",
    namespace: "http://iec.ch/TC57/CIM100#",
};

/// CGMES 2.4.15, with tables in builds with the feature `cgmes-2-4` and where its files are
/// loaded ([`crate::schema_source`]). Without them its files are read as 3.0: the classes are
/// found by name alone, and what 3.0 renamed or dropped is held under a key no profile writes.
pub static CGMES_2_4: Version = Version {
    family: "cgmes-2.4.15",
    name: "2.4.15",
    namespace: "http://iec.ch/TC57/2013/CIM-schema-cim16#",
};

/// Every version, the default one first.
pub static VERSIONS: [&Version; 2] = [&CGMES_3, &CGMES_2_4];

/// NC's `cim:` namespace. A file that binds it is an NC file, whatever else it refers to.
const NC_CIM: &str = "https://cim.ucaiug.io/ns#";

/// Something made once per process for each version, such as an index of its tables.
pub struct PerVersion<T>([OnceLock<T>; VERSIONS.len()]);

impl<T> PerVersion<T> {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self([const { OnceLock::new() }; VERSIONS.len()])
    }

    pub fn get_or_init(&self, version: &Version, init: impl FnOnce() -> T) -> &T {
        let at = (VERSIONS.iter().position(|v| *v == version)).expect("a version in VERSIONS");
        self.0[at].get_or_init(init)
    }
}

/// The registry of CGMES 3.0 and NC. Built once per process.
pub fn type_registry() -> &'static TypeRegistry {
    registry(&CGMES_3).expect("CGMES 3.0 has generated tables")
}

/// The registry of `version` and NC, built once per process; `None` for a version this build
/// has no tables of.
pub fn registry(version: &'static Version) -> Option<&'static TypeRegistry> {
    static BUILT: PerVersion<Option<TypeRegistry>> = PerVersion::new();
    BUILT.get_or_init(version, || build(version)).as_ref()
}

fn build(version: &'static Version) -> Option<TypeRegistry> {
    let mut schema = crate::schema_source::resolve(version.family, generated(version))?;
    if *version == CGMES_3 {
        schema = crate::phases::extend(schema);
    }
    let mut reg = TypeRegistry::of(version);
    // CGMES alone takes the bare-name fallback: an unbound prefix cannot
    // tell the families apart, and CGMES is the historical default.
    reg.add_family("cgmes", schema, true);
    let nc = crate::schema_source::resolve("nc", Some(&crate::nc_classes::SCHEMA))?;
    reg.add_family("nc", nc, false);
    Some(reg)
}

fn generated(version: &Version) -> Option<&'static Schema> {
    if *version == CGMES_3 {
        return Some(&crate::cgmes_classes::SCHEMA);
    }
    #[cfg(feature = "cgmes-2-4")]
    if *version == CGMES_2_4 {
        return Some(&crate::cgmes_2_4_15_classes::SCHEMA);
    }
    None
}

/// The registry for a document that binds `namespaces`: that of the version whose classes it
/// can name, CGMES 3.0's where it binds several or none. NC files name other versions'
/// namespaces to refer to their objects, and are read with 3.0's.
pub fn for_namespaces(namespaces: &[&str]) -> &'static TypeRegistry {
    let binds = |ns: &str| namespaces.iter().any(|n| crate::decode::same_ns(n, ns));
    if binds(NC_CIM) || binds(CGMES_3.namespace) {
        return type_registry();
    }
    (VERSIONS.iter().skip(1))
        .filter(|v| binds(v.namespace))
        .find_map(|v| registry(v))
        .unwrap_or_else(type_registry)
}

/// The registry `class` is from, for code that has an element and not its dataset.
pub fn registry_of(class: &'static ClassDef) -> &'static TypeRegistry {
    let has = |reg: &TypeRegistry| {
        (reg.by_type_name(class.qualified)).is_some_and(|c| std::ptr::eq(c, class))
    };
    let default = type_registry();
    if has(default) {
        return default;
    }
    (VERSIONS.iter().skip(1))
        .filter_map(|v| registry(v))
        .find(|reg| has(reg))
        .unwrap_or(default)
}
