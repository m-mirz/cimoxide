//! Profile families.
//!
//! cimoxide reads two ENTSO-E schema trees that are structurally similar but not
//! identical: CGMES (grid models) and NCP (Network Code Profiles). A `Family`
//! captures every place the two diverge, so the importer and generator stay
//! branch-free and the CGMES output is provably unchanged when NC is added.
//!
//! CGMES 2.4.15 ([`CGMES_2_4`]) is a third, which only files can supply: loaded, it takes
//! the place of CGMES 3.0 ([`Family::table`]), as both use the bare class names.

/// Everything that differs between one profile family and another.
#[derive(Debug)]
pub struct Family {
    /// Short identifier; also the `--families` token and the module name.
    pub id: &'static str,
    /// Prefix on `Element::type_name` and `CimDataset::by_type` keys.
    /// Empty for the default family, which keeps bare names so every existing
    /// consumer is untouched. `:` cannot occur in a CIM class name, so the two
    /// key spaces are provably disjoint.
    pub type_prefix: &'static str,
    /// Default RDFS glob, relative to the workspace root.
    pub default_schema: &'static str,
    /// Profile forced to priority 1 and used as the origin tie-break.
    /// `None` means pure alphabetical ordering.
    pub base_profile: Option<&'static str>,
    /// Namespaces added to `profile_namespaces` even when no class lives in them.
    pub extra_namespaces: &'static [(&'static str, &'static str)],
    /// NCP writes the classifying `cims:stereotype` first and trails profile tags
    /// (`NC`, `profcim`, `deprecated`), so it needs first-match classification.
    /// CGMES relies on the historical last-wins reading.
    pub stereotype_first_wins: bool,
    /// `(TTL file stem, profile tag)` for a family whose SHACL ships no
    /// per-profile manifests. `None` reads the manifests it ships: the files
    /// whose version IRI starts with [`manifest_prefix`](Self::manifest_prefix).
    pub shacl_manifest: Option<&'static [(&'static str, &'static str)]>,
    /// How the family's files name themselves: the start of their
    /// `owl:versionIRI`. See [`crate::profile_file`].
    pub ontology_prefixes: &'static [&'static str],
    /// The namespace its shapes and vocabulary bind to `cim:`, which tells it
    /// from files that share its IRIs but describe another CIM.
    pub cim_namespace: &'static str,
    /// The start of a validation manifest's version IRI, for a family that
    /// ships manifests.
    pub manifest_prefix: Option<&'static str>,
}

pub const CGMES: Family = Family {
    id: "cgmes",
    type_prefix: "",
    default_schema: "CGMES-AP/CGMES/RDFS/61970-600-2_*-AP-Voc-RDFS2020.rdf",
    base_profile: Some("EQ"),
    extra_namespaces: &[
        ("md", "http://iec.ch/TC57/61970-552/ModelDescription/1#"),
        ("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
    ],
    stereotype_first_wins: false,
    shacl_manifest: Some(crate::shacl::cgmes_manifest::MANIFEST),
    // The profiles, and the model header (`61970-552`).
    ontology_prefixes: &[
        "http://iec.ch/TC57/ns/CIM/",
        "http://iec.ch/TC57/61970-552/",
    ],
    cim_namespace: "http://iec.ch/TC57/CIM100#",
    manifest_prefix: None,
};

// NCP's DatasetMetadata profile keyword is "DM", which reads like the `dm` XML
// prefix bound to DifferenceModel in CGMES. They are unrelated: profile codes and
// namespace prefixes live in different tables.
pub const NC: Family = Family {
    id: "nc",
    type_prefix: "nc:",
    default_schema: "NC-AP/NCP/RDFS/*-AP-Voc-RDFS2020.rdf",
    base_profile: None,
    extra_namespaces: &[("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#")],
    stereotype_first_wins: true,
    shacl_manifest: None,
    ontology_prefixes: &[
        "https://ap-con.cim4.eu/",
        "https://ap-val.cim4.eu/",
        "https://ap-voc.cim4.eu/",
        "https://ap.cim4.eu/",
    ],
    cim_namespace: "https://cim.ucaiug.io/ns#",
    manifest_prefix: Some("https://ap-val.cim4.eu/"),
};

/// CGMES 2.4.15, whose files [`crate::cgmes24`] tells apart. There is no generated table for
/// it: it is read where `CIMOXIDE_PROFILES` or an explicit call gives its files.
pub const CGMES_2_4: Family = Family {
    id: "cgmes-2.4.15",
    type_prefix: "",
    default_schema: "CGMES-AP-2.4.15/CGMES/Original/RDFS/*.rdf",
    base_profile: Some("EQ"),
    extra_namespaces: CGMES.extra_namespaces,
    stereotype_first_wins: false,
    shacl_manifest: None,
    ontology_prefixes: &[],
    cim_namespace: "http://iec.ch/TC57/2013/CIM-schema-cim16#",
    manifest_prefix: None,
};

impl Family {
    /// The family whose tables this one's take the place of: itself, but for CGMES 2.4.15.
    pub fn table(&self) -> &'static str {
        if self.is_cgmes_2_4() {
            CGMES.id
        } else {
            self.id
        }
    }

    pub fn is_cgmes_2_4(&self) -> bool {
        self.id == CGMES_2_4.id
    }
}

/// The families with generated tables.
pub const FAMILIES: &[&Family] = &[&CGMES, &NC];

pub fn by_id(id: &str) -> Option<&'static Family> {
    (FAMILIES.iter().copied())
        .chain([&CGMES_2_4])
        .find(|f| f.id == id)
}
