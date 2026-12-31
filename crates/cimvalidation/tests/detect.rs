//! Profile detection from a CGMES `md:FullModel` header, or a DCAT header's
//! `dcterms:conformsTo`, through the index generated from `CGMES/PROF`.

use cimmodel::CimDataset;

fn header(profiles: &[&str]) -> String {
    let profiles: String = profiles
        .iter()
        .map(|p| format!("    <md:Model.profile>{p}</md:Model.profile>\n"))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
         xmlns:cim="http://iec.ch/TC57/CIM100#"
         xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#">
  <md:FullModel rdf:about="urn:uuid:00000000-0000-0000-0000-000000000001">
    <md:Model.created>2026-01-01T00:00:00Z</md:Model.created>
{profiles}  </md:FullModel>
</rdf:RDF>"#
    )
}

fn detect(profiles: &[&str]) -> cimvalidation::Config {
    let ds = CimDataset::decode_str(&header(profiles)).expect("decode");
    cimvalidation::detect_config(&ds)
}

#[test]
fn declared_profiles_map_to_their_codes() {
    let cfg = detect(&[
        "http://iec.ch/TC57/ns/CIM/CoreEquipment-EU/3.0",
        "http://iec.ch/TC57/ns/CIM/SteadyStateHypothesis-EU/3.0",
        "http://iec.ch/TC57/ns/CIM/Dynamics-EU/1.0",
    ]);
    assert_eq!(cfg.profiles, ["DY", "EQ", "SSH"]);
    assert!(cfg.not_solved && !cfg.solved);
}

#[test]
fn state_variables_make_the_set_solved() {
    let cfg = detect(&["http://iec.ch/TC57/ns/CIM/StateVariables-EU/3.0"]);
    assert_eq!(cfg.profiles, ["SV"]);
    assert!(cfg.solved && !cfg.not_solved);
}

#[test]
fn an_unknown_profile_iri_is_ignored() {
    let cfg = detect(&[
        "http://example.com/NotAProfile/1.0",
        "http://iec.ch/TC57/ns/CIM/Topology-EU/3.0",
    ]);
    assert_eq!(cfg.profiles, ["TP"]);
}

/// Every code the index can report is one validation dispatches on
/// or `FH`, the file header, whose rules run for every file anyway.
#[test]
fn the_index_covers_the_cgmes_profiles() {
    let (iris, codes) = cimvalidation::cgmes_profile_index();
    assert_eq!(
        codes,
        [
            "DL", "DY", "EQ", "EQBD", "FH", "GL", "OP", "PH", "SC", "SSH", "SV", "TP"
        ]
    );
    assert!(iris.iter().all(|(_, code)| codes.contains(code)));
}

// ── DCAT headers ───────────────────────────────────────────────────────────

/// A CGMES file with the DCAT header NC uses, as ReliCapGrid's boundary files
/// carry: `conforms_to` are its `dcterms:conformsTo` IRIs.
fn dcat_file(conforms_to: &[&str], body: &str) -> CimDataset {
    let conforms: String = conforms_to
        .iter()
        .map(|c| format!("    <dcterms:conformsTo rdf:resource=\"{c}\"/>\n"))
        .collect();
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
         xmlns:cim="http://iec.ch/TC57/CIM100#"
         xmlns:dcat="http://www.w3.org/ns/dcat#"
         xmlns:dcterms="http://purl.org/dc/terms/">
  <dcat:Dataset rdf:about="urn:uuid:00000000-0000-0000-0000-000000000002">
{conforms}  </dcat:Dataset>
{body}
</rdf:RDF>"#
    );
    CimDataset::decode_str(&xml).expect("decode")
}

#[test]
fn a_dcat_header_declares_cgmes_profiles() {
    let ds = dcat_file(
        &[
            "http://iec.ch/TC57/CIM100#",
            "http://iec.ch/TC57/ns/CIM/CoreEquipment-EU/3.0",
            "http://iec.ch/TC57/ns/CIM/EquipmentBoundary-EU/3.0",
        ],
        "",
    );
    assert_eq!(cimvalidation::detect_config(&ds).profiles, ["EQ", "EQBD"]);
    assert!(cimvalidation::detect_nc_profiles(&ds).is_empty());
}

/// ReliCapGrid's boundary headers name vocabularies only.
#[test]
fn a_vocabulary_is_not_a_profile() {
    let ds = dcat_file(
        &["http://iec.ch/TC57/CIM100#", "https://cim4.eu/ns/nc/2.4#"],
        "",
    );
    assert!(cimvalidation::detect_config(&ds).profiles.is_empty());
}

/// The detected profile's shapes run: a line without its required length.
#[test]
fn shapes_run_on_a_file_with_a_dcat_header() {
    let line = r#"  <cim:ACLineSegment rdf:ID="_line"/>"#;
    let run = |conforms_to: &[&str]| {
        let files = vec![dcat_file(conforms_to, line)];
        let cfg = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
        cimvalidation::validate_files(files, &cfg)
            .into_iter()
            .filter(|v| v.object_id == "_line" && v.rule_id.starts_with("eq:"))
            .count()
    };
    assert!(run(&["http://iec.ch/TC57/ns/CIM/CoreEquipment-EU/3.0"]) > 0);
    assert_eq!(
        run(&["http://iec.ch/TC57/CIM100#"]),
        0,
        "no profile declared, nothing runs"
    );
}

/// Such a file is not one without mistakes: a finding says that it was not checked, and
/// the rules of the profiles that the user names run on it.
#[test]
fn a_header_without_a_known_profile_is_reported() {
    let line = r#"  <cim:ACLineSegment rdf:ID="_line"/>"#;
    let run = |conforms_to: &[&str], body: &str, profiles: Option<Vec<String>>| {
        let files = vec![dcat_file(conforms_to, body)];
        let cfg = cimvalidation::combined_config(&files, profiles, None, true, true, Vec::new());
        cimvalidation::validate_files(files, &cfg)
    };
    let vocabulary = ["http://iec.ch/TC57/CIM100#"];

    let found = run(&vocabulary, line, None);
    let own: Vec<_> = (found.iter())
        .filter(|v| v.rule_id.starts_with("cimoxide:"))
        .collect();
    let [v] = own[..] else { panic!("{own:?}") };
    assert_eq!(v.rule_id, "cimoxide:File.unknownProfile");
    assert_eq!(v.severity, "sh:Warning");
    assert_eq!(v.object_id, "urn:uuid:00000000-0000-0000-0000-000000000002");
    assert!(v.message.contains(vocabulary[0]), "{}", v.message);

    let named = run(&vocabulary, line, Some(vec!["EQ".into()]));
    assert!(named.iter().any(|v| v.object_id == "_line"), "{named:?}");
    assert!(named.iter().all(|v| !v.rule_id.starts_with("cimoxide:")));

    let none = run(&[], line, None);
    assert!(none.iter().any(|v| v.message.contains("names no profile")));
    // Nothing in it that could be validated.
    let empty = run(&vocabulary, "", None);
    assert!(empty.iter().all(|v| !v.rule_id.starts_with("cimoxide:")));
}

// ── files without a header ─────────────────────────────────────────────────

const NO_HEADER: &str = "cimoxide:File.noHeader";

/// The findings on files of `bodies`, without a header but for those of EQ.
fn findings(bodies: &[(bool, &str)], profiles: Option<&[&str]>) -> Vec<(String, String)> {
    let files: Vec<CimDataset> = bodies
        .iter()
        .map(|(eq_header, body)| {
            let header = if *eq_header {
                r#"<md:FullModel rdf:about="urn:uuid:1"><md:Model.profile>http://iec.ch/TC57/ns/CIM/CoreEquipment-EU/3.0</md:Model.profile></md:FullModel>"#
            } else {
                ""
            };
            CimDataset::decode_str(&format!(
                r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
                    xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#"
                    xmlns:cim="http://iec.ch/TC57/CIM100#">{header}{body}</rdf:RDF>"#
            ))
            .unwrap()
        })
        .collect();
    let profiles = profiles.map(|p| p.iter().map(|p| p.to_string()).collect());
    let cfg = cimvalidation::combined_config(&files, profiles, None, false, false, Vec::new());
    cimvalidation::validate_files(files, &cfg)
        .into_iter()
        .map(|v| (v.rule_id, v.object_id))
        .collect()
}

const LINE: &str = r#"<cim:ACLineSegment rdf:ID="_line">
    <cim:ACLineSegment.r>-1</cim:ACLineSegment.r></cim:ACLineSegment>"#;
const NEGATIVE: &str = "eq452:ACLineSegment.r-valueRange";

#[test]
fn no_rules_run_without_a_header_and_a_finding_says_so() {
    assert_eq!(
        findings(&[(false, LINE)], None),
        [(NO_HEADER.to_string(), String::new())]
    );
    // Nothing in it that could be validated.
    assert!(findings(&[(false, "")], None).is_empty());
}

#[test]
fn named_profiles_apply_to_a_file_without_a_header() {
    let found = findings(&[(false, LINE)], Some(&["EQ"]));
    assert!(
        found.contains(&(NEGATIVE.into(), "_line".into())),
        "{found:?}"
    );
    assert!(found.iter().all(|(rule, _)| rule != NO_HEADER));

    let found = findings(&[(false, LINE)], Some(&["TP"]));
    assert!(found.iter().all(|(rule, _)| rule != NEGATIVE), "{found:?}");
}

/// Another file's header does not speak for a file that has none.
#[test]
fn a_file_without_a_header_beside_one_with() {
    let voltage = r#"<cim:BaseVoltage rdf:ID="_bv"/>"#;
    let found = findings(&[(true, voltage), (false, LINE)], None);
    let count = |rule: &str| found.iter().filter(|(r, _)| r == rule).count();
    assert_eq!((count(NO_HEADER), count(NEGATIVE)), (1, 0), "{found:?}");
}
