pub mod violation;
pub use violation::Violation;

pub mod detect;
pub mod phases;
pub mod sparql;
pub use detect::{declared_profiles, detect_config, detect_nc_profiles};

use std::collections::HashSet;

use cimmodel::registry::{CGMES_2_4, CGMES_3, VERSIONS, Version};

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// Profile short names to validate (e.g. "EQ", "SSH"). Empty = all detected.
    pub profiles: Vec<String>,
    /// True if SV profile (power-flow results) is present.
    pub solved: bool,
    /// True if SV profile is absent.
    pub not_solved: bool,
    /// Run common cross-profile checks.
    pub common: bool,
    /// Run CIMdesk modeling quality checks.
    pub quality: bool,
    /// Rule IDs to suppress in the output.
    pub silenced_rules: Vec<String>,
    /// When non-empty, enables the EQBD2 base voltage check.
    pub eqbd_base_voltage_ids: Option<HashSet<String>>,
    /// The profiles whose rules run on a file that declares none, having no header or
    /// one that names no known profile: those the user named. Empty = none run, and
    /// [`validate_files`] reports the file.
    pub undeclared_profiles: Vec<String>,
    /// No file declares a known profile, and the user named no profile: `profiles` is empty
    /// because none is known, not because all are meant.
    pub nothing_declared: bool,
    /// Report what ENTSO-E's rules give as written, also where one is known to be wrong, in
    /// place of our corrections: the findings loaded profile files give, without loading
    /// them. Rules loaded from files always run so ([`validate_files`]).
    pub strict: bool,
}

impl Config {
    /// Whether the rules of `profile` are to run.
    pub fn covers(&self, profile: &str) -> bool {
        if self.profiles.is_empty() {
            !self.nothing_declared
        } else {
            self.profiles.iter().any(|p| p == profile)
        }
    }
}

pub mod helpers;
mod par;
mod version;

// ── property-bag families ──────────────────────────────────────────────────
//
// Elements of both families are property bags; each family's shapes are a
// data table interpreted by `bag`.
pub mod bag;
pub mod shape_source;
pub mod shapes;
#[cfg(feature = "sparql-shapes")]
pub mod sparql_shapes;
#[rustfmt::skip] // written by cimgen
pub mod nc_shapes;
#[rustfmt::skip] // written by cimgen
pub mod nc_profiles;

/// The NC shape table in force: loaded from SHACL if the `dynamic-shapes`
/// feature is on and a directory was supplied, otherwise the generated one.
pub fn nc_shapes() -> &'static [shapes::ShapeDef] {
    static R: std::sync::OnceLock<&'static [shapes::ShapeDef]> = std::sync::OnceLock::new();
    R.get_or_init(|| shape_source::resolve("nc", nc_shapes::SHAPES))
}

/// Profile IRI → short code, and every short code.
pub type ProfileIndex = (
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
);

/// The NC profile index in force. Loaded together with the shapes, since an
/// index and a table from different releases would run the wrong rules.
pub fn nc_profile_index() -> ProfileIndex {
    static R: std::sync::OnceLock<ProfileIndex> = std::sync::OnceLock::new();
    *R.get_or_init(|| {
        shape_source::resolve_profiles("nc", nc_profiles::PROFILE_IRIS, nc_profiles::PROFILES)
    })
}

/// Run one NC profile's shapes against a dataset, and the hand-written rules
/// of the files every NC profile imports (`sparql::nc::validate_local`).
///
/// Separate from `validate_profile_local` so a caller can drive it with an
/// explicit profile code, without depending on header detection.
pub fn validate_nc_profile(
    dataset: &cimmodel::CimDataset,
    profile: &str,
    cfg: &Config,
) -> Vec<Violation> {
    validate_nc_profile_in(dataset, &[], profile, cfg)
}

/// [`validate_nc_profile`] on one file of a set, as [`validate_profile_local_in`].
pub fn validate_nc_profile_in(
    dataset: &cimmodel::CimDataset,
    set: &[cimmodel::CimDataset],
    profile: &str,
    cfg: &Config,
) -> Vec<Violation> {
    let mut v = bag::validate_profile_in(dataset, set, profile, nc_shapes(), cfg);
    // Every NC profile's manifest imports the files these come from, and no
    // other code names one.
    if !replaced("nc") && nc_profile_index().1.contains(&profile) {
        v.extend(sparql::nc::validate_local(dataset));
    }
    v
}

/// The NC rules that relate datasets: the Complex files only the combined
/// manifest imports, as table shapes and hand-written rules, on the merged
/// dataset. [`validate_crossprofile`] runs this when an NC profile is in play.
pub fn validate_nc_merged(dataset: &cimmodel::CimDataset, cfg: &Config) -> Vec<Violation> {
    let mut v = bag::validate_profile(dataset, MERGED_PROFILE, nc_shapes(), cfg);
    if replaced("nc") {
        return v;
    }
    let mut ours = sparql::nc::validate_merged(dataset);
    if cfg.strict {
        sparql::common_solved_mas::at_missing_object(&mut ours);
    }
    v.extend(ours);
    v
}

/// The profile code of the shapes [`validate_nc_merged`] runs: the combined
/// manifest's keyword, as `cimschema::shacl::resolve::MERGED_PROFILE` assigns it.
/// Repeated here because `cimoxide-schema` is optional; a test holds the two
/// together.
pub const MERGED_PROFILE: &str = "ALL";

// ── CGMES shape table ──────────────────────────────────────────────────────
//
// CGMES runs through the same interpreter as NC, reading the typed elements'
// decoder blocks; it replaced ~250k lines of generated per-check functions.
// Its constraint files carry tags rather than profile codes — see
// `cimschema::shacl::cgmes_manifest` — so one table holds the local,
// not-solved, cross-profile and header rules apart.
#[rustfmt::skip] // written by cimgen
pub mod cgmes_shapes;
#[rustfmt::skip] // written by cimgen
pub mod cgmes_profiles;
#[cfg(feature = "cgmes-2-4")]
#[rustfmt::skip] // written by cimgen
pub mod cgmes_2_4_15_shapes;
#[cfg(feature = "cgmes-2-4")]
#[rustfmt::skip] // written by cimgen
pub mod cgmes_2_4_15_profiles;

/// The CGMES 3.0 shape table in force: loaded from SHACL if the `dynamic-shapes`
/// feature is on and a directory was supplied, otherwise the generated one.
pub fn cgmes_shapes() -> &'static [shapes::ShapeDef] {
    version::shapes(&CGMES_3)
}

/// [`cgmes_shapes`] for another version of CGMES; empty where this build has none for it and
/// none were loaded.
pub fn cgmes_shapes_of(version: &'static Version) -> &'static [shapes::ShapeDef] {
    version::shapes(version)
}

fn run_cgmes(
    dataset: &cimmodel::CimDataset,
    active: &[&shapes::ShapeDef],
    cfg: &Config,
) -> Vec<Violation> {
    run_cgmes_in(dataset, &[], active, cfg)
}

fn run_cgmes_in(
    dataset: &cimmodel::CimDataset,
    set: &[cimmodel::CimDataset],
    active: &[&shapes::ShapeDef],
    cfg: &Config,
) -> Vec<Violation> {
    bag::validate_shapes_in(
        dataset,
        set,
        bag::Source::Cgmes,
        active,
        as_written(version::of(dataset).family, cfg),
    )
}

// ── public two-phase API ───────────────────────────────────────────────────

/// Phase 1 — header: validate FullModel/DifferenceModel rules for a single file's dataset.
pub fn validate_header(dataset: &cimmodel::CimDataset, cfg: &Config) -> Vec<Violation> {
    run_cgmes(dataset, version::tagged(version::of(dataset), "HDR"), cfg)
}

/// The SHACL half of [`validate_profile_local`] for one CGMES profile: its
/// local rules. Without the hand-written `sparql` rules or the `cfg.profiles`
/// filter.
pub fn validate_profile_shacl(
    dataset: &cimmodel::CimDataset,
    profile: &str,
    cfg: &Config,
) -> Vec<Violation> {
    run_cgmes(dataset, version::tagged(version::of(dataset), profile), cfg)
}

/// The SHACL half of [`validate_crossprofile`]: every enabled profile's
/// cross-profile rules on the merged dataset, its not-solved (`!NS`, the
/// NotSolvedMAS files) rules when `cfg.not_solved` — written for a model
/// authority set, like the hand-written ones in [`sparql::mas_groups`] — and
/// the rules for every profile when `cfg.common`.
pub fn validate_crossprofile_shacl(dataset: &cimmodel::CimDataset, cfg: &Config) -> Vec<Violation> {
    run_cgmes(
        dataset,
        &crossprofile_shapes(version::of(dataset), cfg),
        cfg,
    )
}

fn crossprofile_shapes(version: &'static Version, cfg: &Config) -> Vec<&'static shapes::ShapeDef> {
    let cgmes_tagged = |tag: &str| version::tagged(version, tag);
    let mut active: Vec<&'static shapes::ShapeDef> = cimschema_cross_profiles()
        .iter()
        .filter(|p| cfg.covers(p))
        .flat_map(|p| cgmes_tagged(&format!("X:{p}")).iter().copied())
        .collect();
    if cfg.not_solved {
        for p in version::profiles(version)
            .1
            .iter()
            .filter(|p| cfg.covers(p))
        {
            active.extend_from_slice(cgmes_tagged(&format!("{p}!NS")));
        }
    }
    if cfg.common {
        active.extend_from_slice(cgmes_tagged("COMMON"));
    }
    active
}

/// The CGMES 3.0 profile index in force: `md:Model.profile` IRI → short code, and
/// every short code, read from `CGMES/PROF`. Loaded together with the shapes,
/// like [`nc_profile_index`].
pub fn cgmes_profile_index() -> ProfileIndex {
    version::profiles(&CGMES_3)
}

/// The profiles with cross-profile rules. Mirrors
/// `cimschema::shacl::cgmes_manifest::CROSS_PROFILES`, which this crate does
/// not depend on outside the `dynamic-shapes` feature.
fn cimschema_cross_profiles() -> &'static [&'static str] {
    &["DL", "DY", "GL", "OP", "SV", "TP"]
}

/// Phase 1 — per-profile: run the local (non-crossprofile) SHACL rules and the SPARQL
/// rules for one profile.
///
/// Pass the single-file dataset for the profile and the combined config (solved/not_solved
/// must reflect the full set of files, not just this file). If `cfg.profiles` is non-empty
/// and does not include `profile`, returns an empty vec — this filter applies to both the
/// SHACL and SPARQL checks.
pub fn validate_profile_local(
    dataset: &cimmodel::CimDataset,
    profile: &str,
    cfg: &Config,
) -> Vec<Violation> {
    validate_profile_local_in(dataset, &[], profile, cfg)
}

/// [`validate_profile_local`] on `dataset`, one of the files `set` validated
/// together, as [`validate_files`] runs it. The rules still see `dataset`
/// alone, except that an NC class check (`sh:class`, `sh:in` on a type) finds
/// the type of a referenced object in whichever file of `set` holds it: a
/// schedule's unit, a remedial action's equipment. Without the set those
/// checks are silent on every association that leaves the file. CGMES's
/// per-profile value types are written for one file and stay so
/// (`bag::any_type`).
pub fn validate_profile_local_in(
    dataset: &cimmodel::CimDataset,
    set: &[cimmodel::CimDataset],
    profile: &str,
    cfg: &Config,
) -> Vec<Violation> {
    if !cfg.covers(profile) {
        return Vec::new();
    }
    // NC profile codes cannot collide with CGMES ones, so one flat
    // `Config::profiles` list carries both families.
    if is_nc(profile) {
        return validate_nc_profile_in(dataset, set, profile, cfg);
    }

    let version = version::of(dataset);
    let mut v = Vec::new();
    let profiles = detect::file_profiles(dataset, cfg);
    if let Some(tag) = version::shape_tag(version, profile, &profiles, |p| cfg.covers(p)) {
        v = run_cgmes_in(dataset, set, version::tagged(version, &tag), cfg);
        if *version == CGMES_2_4 && !replaced(version.family) {
            v.extend(sparql::cgmes24::class_count(dataset, &tag));
        }
    }
    v.extend(match only_ours(version) {
        true => sparql::validate_ours(dataset, profile, cfg),
        false => sparql::validate_profile_local(dataset, profile, cfg),
    });
    v
}

/// Whether `profile` is an NC one. The CGMES codes are checked first: asking the NC index
/// loads the NC table — 170 ms when it comes from SHACL — for data that has no NC in it.
fn is_nc(profile: &str) -> bool {
    !(VERSIONS.iter()).any(|v| version::profiles(v).1.contains(&profile))
        && nc_profile_index().1.contains(&profile)
}

fn names_nc(profiles: &[String]) -> bool {
    profiles.iter().any(|p| is_nc(p))
}

/// Whether of the rules written by hand for CGMES only our own run on `version`: ENTSO-E's
/// are those of 3.0, and files loaded for it bring theirs.
fn only_ours(version: &Version) -> bool {
    *version != CGMES_3 || replaced(version.family)
}

/// Whether a family's rules run as their files state them, which they do with
/// [`Config::strict`] and where its shapes were loaded from files: the findings are then the
/// results SHACL defines, also where a rule is known to be wrong. The built-in tables leave out an mRID that only EQ has to
/// write and types a file cannot know, and report a rule once for each element.
pub(crate) fn as_written(family: &'static str, cfg: &Config) -> bool {
    if cfg.strict {
        return true;
    }
    #[cfg(feature = "dynamic-shapes")]
    return shape_source::constraint_files(family).is_some();
    #[cfg(not(feature = "dynamic-shapes"))]
    {
        let _ = family;
        false
    }
}

/// Whether the files a family's shapes were loaded from do all of its rules
/// ([`profile_queries`]), so that of the hand-written ones only those run that are ours alone.
fn replaced(family: &'static str) -> bool {
    #[cfg(feature = "sparql-shapes")]
    return sparql_shapes::loaded(family).is_some();
    #[cfg(not(feature = "sparql-shapes"))]
    {
        let _ = family;
        false
    }
}

/// Run the `sh:sparql` queries of the files the shapes were loaded from. A query that
/// fails is a finding: otherwise a rule that was not checked looks like one that holds.
#[cfg(feature = "sparql-shapes")]
fn profile_queries(
    per_file: &[cimmodel::CimDataset],
    cfg: &Config,
) -> Vec<(Option<usize>, Violation)> {
    let report = sparql_shapes::run_loaded(per_file, cfg);
    let failed = report.failed.into_iter().map(|(rule, error)| {
        let finding = Violation {
            object_id: String::new(),
            rule_id: "cimoxide:Sparql.failed".into(),
            class: String::new(),
            property: String::new(),
            message: format!("The query of {rule} failed, so it was not checked: {error}"),
            severity: "sh:Warning".into(),
            name: "Sparql.failed".into(),
            description: "A sh:sparql constraint of the loaded profile files could not be run."
                .into(),
        };
        (None, finding)
    });
    report.violations.into_iter().chain(failed).collect()
}

/// Without `sparql-shapes` the queries of loaded files cannot run, and our rules check
/// their constraints, which a warning says.
#[cfg(not(feature = "sparql-shapes"))]
fn profile_queries(
    _per_file: &[cimmodel::CimDataset],
    _cfg: &Config,
) -> Vec<(Option<usize>, Violation)> {
    #[cfg(feature = "dynamic-shapes")]
    if shape_source::constraint_files("cgmes").is_some() {
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            eprintln!(
                "warning: this build cannot run the SPARQL constraints of the loaded profile \
                 files; checking the built-in versions of them"
            );
        });
    }
    Vec::new()
}

/// Phase 2 — crossprofile: run crossprofile SHACL + cross-profile SPARQL on the merged dataset.
///
/// The two halves run concurrently; the SPARQL half spreads its rule groups
/// over threads of its own.
pub fn validate_crossprofile(dataset: &cimmodel::CimDataset, cfg: &Config) -> Vec<Violation> {
    let (sparql, mut v) = par::par_two(
        || match only_ours(version::of(dataset)) {
            true => par::par_groups(dataset, &sparql::merged_groups(cfg, true)),
            false => sparql::validate_crossprofile(dataset, cfg),
        },
        || validate_crossprofile_shacl(dataset, cfg),
    );
    v.extend(sparql);
    if names_nc(&cfg.profiles) {
        v.extend(validate_nc_merged(dataset, cfg));
    }
    v
}

/// Build a combined `Config` by auto-detecting profiles/solved-state across all files,
/// then applying explicit overrides (each `None`/default leaves the detected value).
pub fn combined_config(
    per_file: &[cimmodel::CimDataset],
    profiles: Option<Vec<String>>,
    solved: Option<bool>,
    common: bool,
    quality: bool,
    silenced_rules: Vec<String>,
) -> Config {
    let mut cfg = Config::default();
    for ds in per_file {
        let c = detect_config(ds);
        for p in c.profiles.into_iter().chain(detect_nc_profiles(ds)) {
            if !cfg.profiles.contains(&p) {
                cfg.profiles.push(p);
            }
        }
        cfg.solved |= c.solved;
    }
    cfg.not_solved = !cfg.solved;
    if let Some(p) = profiles {
        cfg.undeclared_profiles = p.clone();
        cfg.profiles = p;
    } else {
        cfg.nothing_declared = cfg.profiles.is_empty();
    }
    if let Some(s) = solved {
        cfg.solved = s;
        cfg.not_solved = !s;
    }
    cfg.common = common;
    cfg.quality = quality;
    cfg.silenced_rules = silenced_rules;
    cfg
}

/// The finding on a file whose objects no profile's rules were run on, as it declares
/// none that is known: without it, an unchecked file looks like one without mistakes.
fn unknown_profiles(dataset: &cimmodel::CimDataset, cfg: &Config) -> Option<Violation> {
    if !detect::file_profiles(dataset, cfg).is_empty() {
        return None;
    }
    // Its first object besides the header; without one there is nothing to check.
    let (mrid, object) = (dataset.entries.iter())
        .filter(|(_, e)| !detect::HEADERS.contains(&e.type_name()))
        .min_by_key(|(mrid, _)| *mrid)?;
    let (name, object_id, message, remedy) = match detect::header(dataset) {
        // Findings name objects, not files: one of its objects says which file it is.
        None => (
            "File.noHeader",
            "",
            format!(
                "The file with the {} {mrid} has no header, so its profiles are not known and \
                 their rules were not run.",
                object.type_name()
            ),
            "Add one, or name the profiles for the validation.",
        ),
        Some((id, iris)) => (
            "File.unknownProfile",
            id,
            if iris.is_empty() {
                "The file's header names no profile, so no profile's rules were run.".into()
            } else {
                format!(
                    "The file's header names no known profile, so no profile's rules were run. \
                     It names: {}.",
                    iris.join(", ")
                )
            },
            "Add the profile there, or name the profiles for the validation.",
        ),
    };
    Some(Violation {
        object_id: object_id.into(),
        rule_id: format!("cimoxide:{name}"),
        class: String::new(),
        property: String::new(),
        message,
        severity: "sh:Warning".into(),
        name: name.into(),
        description: format!(
            "A file declares its profiles in its header, an md:FullModel or a dcat:Dataset. {remedy}"
        ),
    })
}

/// Run full two-phase validation: per-file local checks (header + per-profile SHACL/SPARQL)
/// in parallel, then crossprofile checks on the merged dataset, then apply rule silencing.
///
/// A family whose shapes were loaded from files ([`shape_source`]) has the files' own
/// `sh:sparql` queries run too, in place of our versions of them. Only here: the
/// functions of the single phases leave those constraints out.
///
/// Consumes `per_file` since it merges them into one dataset for phase 2.
pub fn validate_files(per_file: Vec<cimmodel::CimDataset>, cfg: &Config) -> Vec<Violation> {
    validate_files_traced(per_file, cfg)
        .into_iter()
        .map(|(_, v)| v)
        .collect()
}

/// [`validate_files`], with each finding's origin: the index into `per_file`
/// of the file it was found in, or `None` for a finding on the merged dataset.
/// An object several files write is reported against one of them, which
/// `cimlsp` needs to put the finding there.
pub fn validate_files_traced(
    per_file: Vec<cimmodel::CimDataset>,
    cfg: &Config,
) -> Vec<(Option<usize>, Violation)> {
    let found = validate_each(&per_file, cfg);
    let (version, _) = version::of_set(&per_file);
    let merged = has_merged_rules(version, cfg).then(|| merge(per_file.into_iter(), version));
    with_merged(found, merged.as_ref(), cfg)
}

/// [`validate_files`] on files the caller keeps, to validate them again or to read them. It
/// copies them for the merge, where a rule needs that.
pub fn validate_set(per_file: &[cimmodel::CimDataset], cfg: &Config) -> Vec<Violation> {
    let found = validate_each(per_file, cfg);
    let (version, _) = version::of_set(per_file);
    let merged = has_merged_rules(version, cfg).then(|| merge(per_file.iter().cloned(), version));
    with_merged(found, merged.as_ref(), cfg)
        .into_iter()
        .map(|(_, v)| v)
        .collect()
}

type Found = Vec<(Option<usize>, Violation)>;

/// The files of `version` in one, with those that are of none, as NC's.
fn merge(
    files: impl Iterator<Item = cimmodel::CimDataset>,
    version: &Version,
) -> cimmodel::CimDataset {
    let mut merged = cimmodel::CimDataset::new();
    for ds in files.filter(|ds| version::merges(ds, version)) {
        merged.merge(ds);
    }
    merged
}

/// What the rules for single files find, and the queries of loaded files, which have a merge
/// of their own.
fn validate_each(set: &[cimmodel::CimDataset], cfg: &Config) -> (Found, Found) {
    let (queried, local) = par::par_two(
        || profile_queries(set, cfg),
        || {
            par::par_each(set, |ds| {
                let mut v = validate_header(ds, cfg);
                for profile in &detect::file_profiles(ds, cfg) {
                    v.extend(validate_profile_local_in(ds, set, profile, cfg));
                }
                v.extend(unknown_profiles(ds, cfg));
                v
            })
        },
    );
    let mut local: Found = (local.into_iter())
        .enumerate()
        .flat_map(|(i, found)| found.into_iter().map(move |v| (Some(i), v)))
        .collect();
    local.extend(mixed_versions(set).map(|v| (None, v)));
    (local, queried)
}

/// The finding on a set with files of several versions of CGMES, which no rules are for.
fn mixed_versions(set: &[cimmodel::CimDataset]) -> Option<Violation> {
    let (version, one) = version::of_set(set);
    if one {
        return None;
    }
    let count = |v: &&Version| set.iter().filter(|ds| ds.version == Some(*v)).count();
    let files: Vec<String> = (VERSIONS.into_iter())
        .filter(|v| count(v) > 0)
        .map(|v| format!("{} of CGMES {}", count(&v), v.name))
        .collect();
    Some(Violation {
        object_id: String::new(),
        rule_id: "cimoxide:Files.mixedVersions".into(),
        class: String::new(),
        property: String::new(),
        message: format!(
            "The files are of several versions of CGMES: {}. Each was checked by the rules of \
             its own; the rules for the whole model saw those of {} alone.",
            files.join(", "),
            version.name
        ),
        severity: "sh:Warning".into(),
        name: "Files.mixedVersions".into(),
        description: "The files of a model are of one version of CGMES. Convert those of the \
                      older one."
            .into(),
    })
}

/// Whether [`validate_crossprofile`] has a rule to run: CGMES 2.4.15's are all for one file.
fn has_merged_rules(version: &'static Version, cfg: &Config) -> bool {
    !crossprofile_shapes(version, cfg).is_empty()
        || !sparql::merged_groups(cfg, only_ours(version)).is_empty()
        || names_nc(&cfg.profiles)
}

fn with_merged(
    (mut violations, queried): (Found, Found),
    merged: Option<&cimmodel::CimDataset>,
    cfg: &Config,
) -> Found {
    if let Some(merged) = merged {
        let found = validate_crossprofile(merged, cfg);
        violations.extend(found.into_iter().map(|v| (None, v)));
    }
    violations.extend(queried);

    if !cfg.silenced_rules.is_empty() {
        let silenced: HashSet<&str> = cfg.silenced_rules.iter().map(String::as_str).collect();
        violations.retain(|(_, v)| !silenced.contains(v.rule_id.as_str()));
    }
    violations
}
