//! CGMES 2.4.15 with its own profiles (`CIMOXIDE_PROFILES`), run as a user runs it.
//!
//! The expected findings are those of pySHACL with the same files: each file with the rules of
//! its profiles, and the classes of the objects it refers to taken from the whole model.

#![cfg(feature = "sparql")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn cimox(args: &[&str], files: &[PathBuf]) -> Output {
    let profiles = root().join("CGMES-AP-2.4.15");
    assert!(
        profiles.join("CGMES").is_dir(),
        "CGMES-AP-2.4.15 is a submodule: git submodule update --init CGMES-AP-2.4.15"
    );
    Command::new(env!("CARGO_BIN_EXE_cimox"))
        .env("CIMOXIDE_PROFILES", profiles)
        .args(args)
        .args(files)
        .output()
        .expect("run cimox")
}

fn grid(name: &str) -> Vec<PathBuf> {
    let dir = root()
        .join("testdata/benchmark-grids/entsoe-cgmes-2.4.15")
        .join(name);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "xml"))
        .collect();
    files.sort();
    files
}

/// How often each rule reports, and what was said on stderr.
fn validate(files: &[PathBuf]) -> (BTreeMap<String, usize>, String) {
    let run = cimox(&["validate", "--common", "--format", "json"], files);
    let found: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    let mut rules = BTreeMap::new();
    for finding in found.as_array().unwrap() {
        let rule = finding["rule_id"].as_str().unwrap().to_string();
        *rules.entry(rule).or_default() += 1;
    }
    (rules, String::from_utf8(run.stderr).unwrap())
}

fn expected(rules: &[(&str, usize)]) -> BTreeMap<String, usize> {
    rules.iter().map(|(r, n)| (r.to_string(), *n)).collect()
}

#[test]
fn models_are_validated_as_2_4_15() {
    let (found, said) = validate(&grid("microgrid-t4"));
    assert_eq!(
        found,
        expected(&[
            ("cc:ClassCount-property", 32),
            ("dl:DiagramObject.IdentifiedObject-valueType", 31),
            ("dy:AllowedClasses-property", 3),
            ("eqcs:Terminal.RegulatingControl-cardinality", 1),
        ])
    );
    assert_eq!(said, "", "nothing to warn of");

    let (found, _) = validate(&grid("microgrid-bc"));
    assert_eq!(
        found,
        expected(&[
            ("cc:ClassCount-property", 52),
            ("eqcs:Terminal.RegulatingControl-cardinality", 1),
            ("fh:Model.modelingAuthoritySet-cardinality", 1),
        ])
    );

    // Its equipment file declares operation and short-circuit data as well.
    assert_eq!(validate(&grid("minigrid")).0, expected(&[]));
}

/// An equipment file with a line and its zero-sequence resistance, which declares `profiles`.
fn line(name: &str, profiles: &[&str]) -> PathBuf {
    let declared: String = (profiles.iter())
        .map(|p| format!("<md:Model.profile>http://entsoe.eu/CIM/{p}/3/1</md:Model.profile>"))
        .collect();
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(
        &path,
        format!(
            r##"<rdf:RDF xmlns:cim="http://iec.ch/TC57/2013/CIM-schema-cim16#" xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <md:FullModel rdf:about="urn:uuid:5b2c6fd1-0c5e-4b0e-8f7e-3f1f0a4d2a11">{declared}</md:FullModel>
  <cim:ACLineSegment rdf:ID="_8f3c4a52-6a0f-4d8c-9d2b-0a1b2c3d4e5f"><cim:ACLineSegment.r0>1</cim:ACLineSegment.r0></cim:ACLineSegment>
</rdf:RDF>"##
        ),
    )
    .unwrap();
    path
}

#[test]
fn equipment_is_checked_by_the_profiles_declared_together() {
    let core = validate(&[line("core.xml", &["EquipmentCore"])]).0;
    assert_eq!(core["eq:ACLineSegment-AllowedProperties"], 1, "{core:?}");
    assert!(!core.keys().any(|r| r.starts_with("eqcs:")), "{core:?}");

    let both = ["EquipmentCore", "EquipmentShortCircuit"];
    let both = validate(&[line("both.xml", &both)]).0;
    assert_eq!(both["eqcs:ACLineSegment.x0-cardinality"], 1, "{both:?}");
    assert!(!both.keys().any(|r| r.starts_with("eq:")), "{both:?}");
    assert!(
        !both.keys().any(|r| r.contains("AllowedProperties")),
        "{both:?}"
    );
}

#[test]
fn converting_to_3_0_needs_the_tables_of_3_0() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("not-written");
    let out = out.to_str().unwrap();
    let case = root().join("testdata/benchmark-grids/matpower/case14.m");
    for files in [grid("minigrid"), vec![case]] {
        let run = cimox(&["convert", "--out", out], &files);
        let said = String::from_utf8_lossy(&run.stderr);
        assert!(!run.status.success());
        assert!(said.contains("without CIMOXIDE_PROFILES"), "{said}");
    }
}
