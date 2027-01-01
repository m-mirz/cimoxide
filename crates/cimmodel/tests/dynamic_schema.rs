//! The runtime RDFS loader must reproduce the generated class table exactly.
#![cfg(feature = "dynamic-schema")]

use std::path::Path;

use cimmodel::base::Schema;
use cimmodel::schema_source;

fn rdfs_dir() -> &'static Path {
    Path::new("../../NC-AP/NCP/RDFS")
}

fn cgmes_rdfs_dir() -> &'static Path {
    Path::new("../../CGMES-AP/CGMES/RDFS")
}

/// The loader and `cimgen::generator::classes_gen` build the same table by
/// separate code paths. Nothing but this test stops them drifting apart.
#[test]
fn runtime_table_matches_generated() {
    compare(
        schema_source::load_table("nc", rdfs_dir()).unwrap(),
        &cimmodel::nc_classes::SCHEMA,
    );
}

/// The same for CGMES, whose class table decoding has used since the
/// generated structs went away.
#[test]
fn cgmes_runtime_table_matches_generated() {
    compare(
        schema_source::load_table("cgmes", cgmes_rdfs_dir()).unwrap(),
        &cimmodel::cgmes_classes::SCHEMA,
    );
}

/// And for CGMES 2.4.15, whose vocabulary is spread over more files.
#[cfg(feature = "cgmes-2-4")]
#[test]
fn cgmes_2_4_15_runtime_table_matches_generated() {
    let dir = Path::new("../../CGMES-AP-2.4.15/CGMES/Original/RDFS");
    compare(
        schema_source::load_table("cgmes-2.4.15", dir).unwrap(),
        &cimmodel::cgmes_2_4_15_classes::SCHEMA,
    );
}

fn compare(dynamic: &Schema, generated: &Schema) {
    assert_eq!(dynamic.profiles, generated.profiles, "profiles");
    assert_eq!(dynamic.namespaces, generated.namespaces, "namespaces");
    assert_eq!(
        dynamic.enums.len(),
        generated.enums.len(),
        "enumeration count"
    );
    for (d, g) in dynamic.enums.iter().zip(generated.enums) {
        assert_eq!(
            (d.ns, d.local, d.comment),
            (g.ns, g.local, g.comment),
            "enumeration {}",
            g.local
        );
        let values = |e: &cimmodel::base::EnumDef| {
            e.values
                .iter()
                .map(|v| (v.id, v.comment))
                .collect::<Vec<_>>()
        };
        assert_eq!(values(d), values(g), "{}: values", g.local);
    }
    let (dynamic, generated) = (dynamic.classes, generated.classes);
    assert_eq!(
        dynamic.len(),
        generated.len(),
        "class count differs: {} from RDFS, {} generated",
        dynamic.len(),
        generated.len()
    );

    for (d, g) in dynamic.iter().zip(generated.iter()) {
        assert_eq!(d.qualified, g.qualified, "class ordering differs");
        assert_eq!(d.ns, g.ns, "{}: namespace", g.qualified);
        assert_eq!(d.local, g.local, "{}: local name", g.qualified);
        // The index, not a name — a mismatch here means the class ids diverged
        // and every super_class link points somewhere else.
        assert_eq!(d.super_class, g.super_class, "{}: super class", g.qualified);
        assert_eq!(d.concrete, g.concrete, "{}: concrete", g.qualified);
        assert_eq!(d.origins, g.origins, "{}: origins", g.qualified);
        assert_eq!(d.comment, g.comment, "{}: comment", g.qualified);

        assert_eq!(
            d.attrs.len(),
            g.attrs.len(),
            "{}: attribute count",
            g.qualified
        );
        for (da, ga) in d.attrs.iter().zip(g.attrs.iter()) {
            assert_eq!(da.id, ga.id, "{}: attribute id", g.qualified);
            assert_eq!(da.ns, ga.ns, "{}.{}: namespace", g.qualified, ga.id);
            assert_eq!(da.kind, ga.kind, "{}.{}: kind", g.qualified, ga.id);
            assert_eq!(da.range, ga.range, "{}.{}: range", g.qualified, ga.id);
            assert_eq!(da.is_list, ga.is_list, "{}.{}: is_list", g.qualified, ga.id);
            assert_eq!(da.used, ga.used, "{}.{}: used", g.qualified, ga.id);
            assert_eq!(da.xsd, ga.xsd, "{}.{}: xsd", g.qualified, ga.id);
            assert_eq!(
                da.value_ns, ga.value_ns,
                "{}.{}: value_ns",
                g.qualified, ga.id
            );
            assert_eq!(da.origins, ga.origins, "{}.{}: origins", g.qualified, ga.id);
            assert_eq!(da.comment, ga.comment, "{}.{}: comment", g.qualified, ga.id);
        }
    }
}

#[test]
fn unknown_family_is_rejected() {
    assert!(schema_source::load_table("nope", rdfs_dir()).is_err());
}

/// A family's vocabularies are not in another family's directory.
#[test]
fn a_family_does_not_load_from_another_familys_directory() {
    assert!(schema_source::load_table("cgmes", rdfs_dir()).is_err());
}

/// Each directory serves the family whose vocabularies it holds, by what its
/// files declare.
#[test]
fn a_directory_is_matched_to_its_family() {
    use schema_source::family_of_dir;
    assert_eq!(family_of_dir(rdfs_dir()).map(|f| f.id), Some("nc"));
    assert_eq!(family_of_dir(cgmes_rdfs_dir()).map(|f| f.id), Some("cgmes"));
    assert!(family_of_dir(Path::new("../../testdata")).is_none());
}

/// Both families' vocabularies in one directory: each loads its own, as from ENTSO-E's tree,
/// although NC's file names also fit CGMES's.
#[test]
fn a_directory_of_both_families_serves_each_its_own() {
    let both = Path::new(env!("CARGO_TARGET_TMPDIR")).join("both-vocabularies");
    let _ = std::fs::remove_dir_all(&both);
    std::fs::create_dir_all(&both).unwrap();
    for dir in [rdfs_dir(), cgmes_rdfs_dir()] {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(&path, both.join(path.file_name().unwrap())).unwrap();
        }
    }
    assert!(schema_source::family_of_dir(&both).is_none());
    compare(
        schema_source::load_table("nc", &both).unwrap(),
        &cimmodel::nc_classes::SCHEMA,
    );
    compare(
        schema_source::load_table("cgmes", &both).unwrap(),
        &cimmodel::cgmes_classes::SCHEMA,
    );
}

/// What `CIMOXIDE_PROFILES` loads, given ENTSO-E's two repositories: both families'
/// class tables, the generated ones.
#[test]
fn the_profiles_variable_loads_the_generated_tables() {
    assert_eq!(schema_source::PROFILES_ENV, "CIMOXIDE_PROFILES");
    let pool = cimschema::profile_file::Pool::scan(&[
        Path::new("../../CGMES-AP").to_path_buf(),
        Path::new("../../NC-AP").to_path_buf(),
    ]);
    compare(
        schema_source::load_pool_table("nc", &pool).unwrap(),
        &cimmodel::nc_classes::SCHEMA,
    );
    compare(
        schema_source::load_pool_table("cgmes", &pool).unwrap(),
        &cimmodel::cgmes_classes::SCHEMA,
    );
}

#[test]
fn missing_directory_is_an_error_not_a_panic() {
    assert!(schema_source::load_table("nc", Path::new("/nonexistent/nope")).is_err());
}
