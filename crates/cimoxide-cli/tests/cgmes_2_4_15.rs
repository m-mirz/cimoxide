//! CGMES 2.4.15 with the built-in rules and with its profile files (`CIMOXIDE_PROFILES`), run as
//! a user runs it.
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

fn loaded(args: &[&str], files: &[PathBuf]) -> Output {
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

fn built_in(args: &[&str], files: &[PathBuf]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cimox"))
        .env_remove("CIMOXIDE_PROFILES")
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

/// The findings of `run`, in an order of their own, and what was said on stderr.
fn findings(run: Output) -> (Vec<serde_json::Value>, String) {
    let mut found: Vec<serde_json::Value> = serde_json::from_slice(&run.stdout).unwrap();
    found.sort_by_key(|f| f.to_string());
    (found, String::from_utf8(run.stderr).unwrap())
}

/// How often each rule reports, and what was said on stderr: the same with the loaded files and
/// with the built-in rules as written.
fn validate(files: &[PathBuf]) -> (BTreeMap<String, usize>, String) {
    let args = ["validate", "--common", "--format", "json"];
    let (found, said) = findings(loaded(&args, files));
    let strict = findings(built_in(&[&args[..], &["--strict"]].concat(), files));
    assert_eq!(strict, (found.clone(), said.clone()));
    let mut rules = BTreeMap::new();
    for finding in &found {
        let rule = finding["rule_id"].as_str().unwrap().to_string();
        *rules.entry(rule).or_default() += 1;
    }
    (rules, said)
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

/// The conversion makes 3.0 whichever files are loaded.
#[test]
fn converting_gives_3_0_with_the_files_loaded() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("converted-with-2.4.15");
    let _ = std::fs::remove_dir_all(&out);
    let run = loaded(
        &["convert", "--out", out.to_str().unwrap()],
        &grid("minigrid"),
    );
    assert!(run.status.success(), "{run:?}");
    let mut files = 0;
    for file in std::fs::read_dir(&out).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|x| x == "xml") {
            files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!text.contains("CIM-schema-cim16"), "{}", path.display());
        }
    }
    assert!(files > 0);
}

/// Files of both versions in one run: each is checked by its own rules, and a finding says so.
#[test]
fn files_of_two_versions_are_told_of() {
    let old = grid("microgrid-t4");
    let new = root().join("testdata/test_001.xml");
    let args = ["validate", "--common", "--format", "json"];
    let rules = |files: &[PathBuf]| -> Vec<String> {
        let (found, _) = findings(built_in(&args, files));
        (found.iter())
            .map(|f| f["rule_id"].as_str().unwrap().to_string())
            .collect()
    };
    let mixed = "cimoxide:Files.mixedVersions";
    let alone = rules(&old);
    assert!(alone.iter().all(|r| r != mixed));
    let both = rules(&[&old[..], &[new]].concat());
    assert_eq!(both.iter().filter(|r| *r == mixed).count(), 1, "{both:?}");
    let values = "dl:DiagramObject.IdentifiedObject-valueType";
    let count = |found: &[String]| found.iter().filter(|r| *r == values).count();
    assert_eq!(count(&both), count(&alone));
}
