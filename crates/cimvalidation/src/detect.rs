use crate::Config;
use cimmodel::CimDataset;

/// The short code for a CGMES profile IRI, from `CGMES/PROF` via
/// [`crate::cgmes_profile_index`].
fn uri_to_short_name(uri: &str) -> Option<&'static str> {
    crate::cgmes_profile_index()
        .0
        .iter()
        .find(|(iri, _)| *iri == uri)
        .map(|(_, code)| *code)
}

fn collect_profiles_from_type(
    dataset: &CimDataset,
    type_name: &str,
    seen: &mut std::collections::HashSet<&'static str>,
) {
    for mrid in dataset.by_type.get(type_name).into_iter().flatten() {
        let entry = match dataset.entries.get(mrid) {
            Some(e) => e,
            None => continue,
        };
        let Some(model) = crate::sparql::Fields::of_class(entry, type_name) else {
            continue;
        };
        for p in model.texts("Model.profile") {
            let p = p.trim();
            if !p.is_empty()
                && let Some(short) = uri_to_short_name(p)
            {
                seen.insert(short);
            }
        }
    }
}

/// Inspects dataset model headers and returns a Config with profiles, solved, and not_solved populated.
///
/// A CGMES profile is declared by an `md:FullModel`/`md:DifferenceModel`'s
/// `Model.profile`, or by a DCAT header's `dcterms:conformsTo` naming the same
/// profile IRI — the header NC uses, which CGMES datasets may carry instead.
/// A `conformsTo` naming a vocabulary (`http://iec.ch/TC57/CIM100#`) declares
/// no profile.
pub fn detect_config(dataset: &CimDataset) -> Config {
    let mut seen: std::collections::HashSet<&'static str> = std::collections::HashSet::new();
    collect_profiles_from_type(dataset, "FullModel", &mut seen);
    collect_profiles_from_type(dataset, "DifferenceModel", &mut seen);
    for iri in conforms_to(dataset) {
        if let Some(short) = uri_to_short_name(iri.trim()) {
            seen.insert(short);
        }
    }

    let mut profiles: Vec<String> = seen.iter().map(|s| s.to_string()).collect();
    profiles.sort();

    let is_solved = seen.contains("SV");
    Config {
        profiles,
        solved: is_solved,
        not_solved: !is_solved,
        ..Config::default()
    }
}

/// The classes of a file's header, the object that declares its profiles: CGMES's
/// `md:FullModel` and `dm:DifferenceModel`, or a DCAT one.
pub(crate) const HEADERS: [&str; 4] = [
    "FullModel",
    "DifferenceModel",
    "nc:Dataset",
    "nc:DifferenceSet",
];

/// The known profiles that a file's header declares.
pub fn declared_profiles(dataset: &CimDataset) -> Vec<String> {
    let mut profiles = detect_config(dataset).profiles;
    profiles.extend(detect_nc_profiles(dataset));
    profiles
}

/// The profiles whose rules run on one file: those its header declares, or, where it
/// declares none, those `cfg` names for such files.
pub(crate) fn file_profiles(dataset: &CimDataset, cfg: &Config) -> Vec<String> {
    let declared = declared_profiles(dataset);
    if declared.is_empty() {
        return cfg.undeclared_profiles.clone();
    }
    declared
}

/// The tag of the shapes to run for `profile` on a file: the profile's code. CGMES 2.4.15 has
/// one set of shapes for all of an equipment file's profiles together, which run with the
/// first of them, and none for the others.
pub(crate) fn shape_tag(dataset: &CimDataset, profile: &str, cfg: &Config) -> Option<String> {
    const EQUIPMENT: [&str; 3] = ["EQ", "OP", "SC"];
    if !crate::shape_source::is_cgmes_2_4() || !EQUIPMENT.contains(&profile) {
        return Some(profile.to_string());
    }
    let profiles = file_profiles(dataset, cfg);
    let runs = |p: &&str| cfg.covers(p) && profiles.iter().any(|q| q == p);
    if EQUIPMENT.iter().copied().find(runs).unwrap_or("EQ") != profile {
        return None;
    }
    #[cfg(feature = "dynamic-shapes")]
    return cimschema::cgmes24::file_tags(&profiles)
        .into_iter()
        .find(|t| t.starts_with("EQ") && t != "EQBD");
    #[cfg(not(feature = "dynamic-shapes"))]
    None
}

/// The first header of a file, by mRID, and what it says its profiles are.
pub(crate) fn header(dataset: &CimDataset) -> Option<(&str, Vec<&str>)> {
    let mrid = HEADERS
        .iter()
        .flat_map(|t| dataset.by_type.get(*t).into_iter().flatten())
        .min()?;
    let mut iris: Vec<&str> = conforms_to(dataset).collect();
    for class in ["FullModel", "DifferenceModel"] {
        for id in dataset.by_type.get(class).into_iter().flatten() {
            if let Some(model) = crate::sparql::Fields::of_class(&dataset.entries[id], class) {
                iris.extend(model.texts("Model.profile"));
            }
        }
    }
    Some((mrid, iris))
}

// ── NC / property-bag families ─────────────────────────────────────────────

/// Profile codes an NC dataset declares conformance to.
///
/// CGMES announces its profiles in an `md:FullModel` header whose
/// `Model.profile` values are matched against `CGMES/PROF`'s index above. NC
/// uses a DCAT header instead: a `dcat:Dataset` with `dcterms:conformsTo`
/// naming profile IRIs, which `NCP/PROF` maps to short codes.
///
/// The field key is the bare `conformsTo`, because the decoder keys fields by
/// the XML local name and the predicate is written `<dcterms:conformsTo>`.
pub fn detect_nc_profiles(dataset: &CimDataset) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for iri in conforms_to(dataset) {
        if let Some(code) = nc_profile_code(iri)
            && !seen.iter().any(|s| s == code)
        {
            seen.push(code.to_string());
        }
    }
    seen.sort();
    seen
}

/// Every `dcterms:conformsTo` of the dataset's DCAT headers (`dcat:Dataset`,
/// `dm:DifferenceSet`, which decode as `nc:` classes in either family).
/// Written as `rdf:resource` in practice, but a plain literal is legal too, so
/// both are read.
fn conforms_to(dataset: &CimDataset) -> impl Iterator<Item = &str> {
    ["nc:Dataset", "nc:DifferenceSet"]
        .into_iter()
        .flat_map(|t| dataset.by_type.get(t).into_iter().flatten())
        .filter_map(|mrid| dataset.entries.get(mrid))
        .flat_map(|el| {
            el.get_refs("conformsTo")
                .iter()
                .map(String::as_str)
                .chain(el.get_str("conformsTo"))
        })
}

/// The short code for a profile IRI, if it names one.
///
/// A dataset may declare the base IRI or a version IRI; the descriptors list
/// both. An IRI the descriptors do not know is not an NC profile.
pub fn nc_profile_code(iri: &str) -> Option<&'static str> {
    let iri = iri.trim();
    crate::nc_profile_index()
        .0
        .iter()
        .find(|(known, _)| *known == iri)
        .map(|(_, code)| *code)
}
