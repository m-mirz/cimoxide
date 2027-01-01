//! The CGMES rules in force, for each version of CGMES ([`cimmodel::registry::Version`]).
//!
//! A file is checked by the rules of its own version, which its dataset tells. The versions'
//! rules are made differently:
//!
//! - **3.0** has rules for a file and for the merged model ([`crate::validate_crossprofile`]),
//!   and `sh:sparql` rules, of which [`crate::sparql`] has versions in Rust.
//! - **2.4.15** has rules for a file alone, all in the shape table but one
//!   ([`crate::sparql::cgmes24`]).

use std::collections::HashMap;

use cimmodel::CimDataset;
use cimmodel::registry::{CGMES_2_4, CGMES_3, PerVersion, Version};

use crate::shapes::ShapeDef;
use crate::{ProfileIndex, shape_source};

/// The version whose rules are for `dataset`.
pub(crate) fn of(dataset: &CimDataset) -> &'static Version {
    dataset.registry().version()
}

/// The version a merge of `set` is checked as, and whether all of its files are of it. Of a
/// set with files of several it is 3.0, the only one with rules for a merge.
pub(crate) fn of_set(set: &[CimDataset]) -> (&'static Version, bool) {
    let mut versions: Vec<&'static Version> = set.iter().filter_map(|ds| ds.version).collect();
    versions.sort_by_key(|v| **v != CGMES_3);
    versions.dedup();
    let first = versions.first().copied().unwrap_or(&CGMES_3);
    (first, versions.iter().all(|v| *v == first))
}

/// Whether `dataset` goes into the merge of its set, which is checked as `version`: all but
/// the files of another one.
pub(crate) fn merges(dataset: &CimDataset, version: &Version) -> bool {
    dataset.version.is_none_or(|v| v == version)
}

/// The shape table of `version`.
pub(crate) fn shapes(version: &'static Version) -> &'static [ShapeDef] {
    static SHAPES: PerVersion<&[ShapeDef]> = PerVersion::new();
    SHAPES.get_or_init(version, || {
        shape_source::resolve(version.family, generated(version).0)
    })
}

/// The shapes of `version` carrying one manifest tag.
pub(crate) fn tagged(version: &'static Version, tag: &str) -> &'static [&'static ShapeDef] {
    type Index = HashMap<&'static str, Vec<&'static ShapeDef>>;
    static INDEX: PerVersion<Index> = PerVersion::new();
    let index = INDEX.get_or_init(version, || {
        let mut index = Index::new();
        for shape in shapes(version) {
            for tag in shape.profiles {
                index.entry(*tag).or_default().push(shape);
            }
        }
        index
    });
    index.get(tag).map_or(&[], Vec::as_slice)
}

/// The profile index of `version`: `md:Model.profile` IRI → short code, and every code.
/// Loaded together with the shapes, like [`crate::nc_profile_index`].
pub(crate) fn profiles(version: &'static Version) -> ProfileIndex {
    static PROFILES: PerVersion<ProfileIndex> = PerVersion::new();
    *PROFILES.get_or_init(version, || {
        let (_, iris, codes) = generated(version);
        let (iris, codes) = shape_source::resolve_profiles(version.family, iris, codes);
        if *version != CGMES_3 {
            return (iris, codes);
        }
        // Beside CGMES's own: the file of `cimmodel::phases`.
        let mut iris = iris.to_vec();
        iris.push((cimmodel::phases::PROFILE, cimmodel::phases::CODE));
        let mut codes = codes.to_vec();
        codes.push(cimmodel::phases::CODE);
        codes.sort_unstable();
        (Vec::leak(iris), Vec::leak(codes))
    })
}

/// The generated shapes and profile index of `version`, empty where this build has none.
fn generated(
    version: &Version,
) -> (
    &'static [ShapeDef],
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
) {
    if *version == CGMES_3 {
        use crate::{cgmes_profiles, cgmes_shapes};
        return (
            cgmes_shapes::SHAPES,
            cgmes_profiles::PROFILE_IRIS,
            cgmes_profiles::PROFILES,
        );
    }
    #[cfg(feature = "cgmes-2-4")]
    if *version == CGMES_2_4 {
        use crate::{cgmes_2_4_15_profiles, cgmes_2_4_15_shapes};
        return (
            cgmes_2_4_15_shapes::SHAPES,
            cgmes_2_4_15_profiles::PROFILE_IRIS,
            cgmes_2_4_15_profiles::PROFILES,
        );
    }
    (&[], &[], &[])
}

/// The tag of the shapes that run for `profile` on a file of `version` with these profiles:
/// the profile's code. CGMES 2.4.15 has one set of shapes for all of an equipment file's
/// profiles together, which run with the first of them, and none for the others.
pub(crate) fn shape_tag(
    version: &Version,
    profile: &str,
    profiles: &[String],
    runs: impl Fn(&str) -> bool,
) -> Option<String> {
    const EQUIPMENT: [&str; 3] = ["EQ", "OP", "SC"];
    if *version != CGMES_2_4 || !EQUIPMENT.contains(&profile) {
        return Some(profile.to_string());
    }
    let has = |code: &str| profiles.iter().any(|p| p == code);
    let first = (EQUIPMENT.into_iter()).find(|p| has(p) && runs(p));
    if first.unwrap_or("EQ") != profile {
        return None;
    }
    // As `cimschema::cgmes24::file_tags` names the variants.
    let mut tag = "EQ".to_string();
    for addition in ["OP", "SC"] {
        if has(addition) {
            tag = format!("{tag}+{addition}");
        }
    }
    Some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_equipment_variants_are_named_as_their_files() {
        for (given, runs_with) in [
            (vec!["EQ"], "EQ"),
            (vec!["EQ", "OP"], "EQ"),
            (vec!["EQ", "SC"], "EQ"),
            (vec!["EQ", "OP", "SC"], "EQ"),
            (vec!["SC"], "SC"),
        ] {
            let profiles: Vec<String> = given.iter().map(|p| p.to_string()).collect();
            let tag = |p: &str| shape_tag(&CGMES_2_4, p, &profiles, |_| true);
            let named = cimschema::cgmes24::file_tags(&profiles);
            assert_eq!(tag(runs_with), named.into_iter().next(), "{given:?}");
            for other in given.iter().filter(|p| **p != runs_with) {
                assert_eq!(tag(other), None, "{given:?}");
            }
        }
    }
}
