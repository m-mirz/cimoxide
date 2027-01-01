//! Which rules run on a family whose shapes were loaded from files: all of them the files'.
//!
//! The files are ENTSO-E's with changes, so that a finding tells whose rule it is. Loading
//! is once per process, hence one test.

#![cfg(feature = "sparql-shapes")]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cimmodel::CimDataset;
use cimvalidation::{Config, shape_source, sparql, validate_files};

const VOLTAGE: &str = "svs456:SvVoltage.v-absoluteLimit";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

/// ENTSO-E's CGMES files in a directory of their own, `edit`ed by file name.
fn edited_profiles(edit: impl Fn(&str, String) -> String) -> PathBuf {
    let to = std::env::temp_dir().join(format!("cimoxide-loaded-rules-{}", std::process::id()));
    for part in ["SHACL", "PROF", "RDFS"] {
        std::fs::create_dir_all(to.join(part)).unwrap();
        for entry in std::fs::read_dir(root().join("CGMES-AP/CGMES").join(part)).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            let text = edit(name, std::fs::read_to_string(&path).unwrap());
            std::fs::write(to.join(part).join(name), text).unwrap();
        }
    }
    to
}

fn rules(files: &[CimDataset], cfg: &Config) -> BTreeSet<String> {
    validate_files(files.to_vec(), cfg)
        .into_iter()
        .map(|v| v.rule_id)
        .collect()
}

/// A file with nothing but a header of `profile`, depending on no other.
fn header(id: &str, profile: &str) -> CimDataset {
    CimDataset::decode_str(&format!(
        r#"<rdf:RDF xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><md:FullModel rdf:about="urn:uuid:{id}"><md:Model.profile>http://iec.ch/TC57/ns/CIM/{profile}</md:Model.profile></md:FullModel></rdf:RDF>"#
    ))
    .unwrap()
}

#[test]
fn loaded_files_bring_all_their_rules() {
    let dir = edited_profiles(|name, text| match name {
        // ENTSO-E's query of this rule misspells TopologicalNode and never fires. One that
        // always does shows that the files' version ran.
        "61970-456_StateVariables-AP-Con-Complex-SolvedMAS-SHACL.ttl" => {
            let at = text
                .find("svs456:SvVoltage.v-absoluteLimitSparql\n")
                .unwrap();
            let from = at + text[at..].find("\"\"\"").unwrap() + 3;
            let to = from + text[from..].find("\"\"\"").unwrap();
            format!(
                "{} SELECT $this WHERE {{ $this a cim:SvVoltage }} {}",
                &text[..from],
                &text[to..]
            )
        }
        // A rule that is no `sh:sparql`, under another name for SC.
        "61970-600-1_Prof10-Header-AP-Con-Complex-SHACL.ttl" => {
            text.replace("prof10:PROF10-SC", "prof10:Renamed")
        }
        _ => text,
    });
    shape_source::load_from("cgmes", &dir.join("SHACL")).unwrap();

    let sv = [CimDataset::decode_str(
        r##"<rdf:RDF xmlns:cim="http://iec.ch/TC57/CIM100#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><cim:SvVoltage rdf:ID="_v"><cim:SvVoltage.v>40</cim:SvVoltage.v></cim:SvVoltage></rdf:RDF>"##,
    )
    .unwrap()];
    let cfg = Config {
        profiles: vec!["SV".into()],
        solved: true,
        ..Config::default()
    };
    // No node, so no nominal voltage: our rule is silent.
    assert!(rules(&sv, &cfg).contains(VOLTAGE));
    let ours = sparql::validate_crossprofile(&sv[0], &cfg);
    assert!(!ours.iter().any(|v| v.rule_id == VOLTAGE));
    let silenced = Config {
        silenced_rules: vec![VOLTAGE.into()],
        ..cfg
    };
    assert!(!rules(&sv, &silenced).contains(VOLTAGE));

    let headers = [
        header("a", "CoreEquipment-EU/3.0"),
        header("b", "ShortCircuit-EU/3.0"),
    ];
    let cfg = cimvalidation::combined_config(&headers, None, None, false, false, vec![]);
    let found = rules(&headers, &cfg);
    assert!(found.contains("prof10:PROF10-EQ"), "{found:?}");
    assert!(!found.contains("prof10:PROF10-SC"), "{found:?}");
    assert!(found.contains("prof10:Renamed"), "{found:?}");
    let mut both = headers[0].clone();
    both.merge(headers[1].clone());
    let ours = sparql::validate_crossprofile(&both, &cfg);
    assert!(ours.iter().any(|v| v.rule_id == "prof10:PROF10-SC"));

    results_are_those_of_shacl();

    std::fs::remove_dir_all(dir).unwrap();
}

/// What the built-in tables leave out or sum up is reported as SHACL defines it.
fn results_are_those_of_shacl() {
    let file = |body: &str| {
        CimDataset::decode_str(&format!(
            r##"<rdf:RDF xmlns:cim="http://iec.ch/TC57/CIM100#" xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">{body}</rdf:RDF>"##
        ))
        .unwrap()
    };
    let model = |id: &str, profile: &str| {
        format!(
            r#"<md:FullModel rdf:about="urn:uuid:{id}"><md:Model.profile>http://iec.ch/TC57/ns/CIM/{profile}/3.0</md:Model.profile></md:FullModel>"#
        )
    };
    let files = [
        file(&format!(
            r##"{}<cim:Breaker rdf:ID="_b"/>"##,
            model("e", "CoreEquipment-EU")
        )),
        file(&format!(
            r##"{}<cim:Equipment rdf:about="#_b"/>"##,
            model("s", "SteadyStateHypothesis-EU")
        )),
        file(&format!(
            r##"{}<cim:SvStatus rdf:ID="_st"><cim:SvStatus.ConductingEquipment rdf:resource="#_b"/></cim:SvStatus><cim:SvVoltage rdf:ID="_v1"><cim:SvVoltage.TopologicalNode rdf:resource="#_gone"/></cim:SvVoltage><cim:SvVoltage rdf:ID="_v2"><cim:SvVoltage.TopologicalNode rdf:resource="#_gone"/></cim:SvVoltage>"##,
            model("v", "StateVariables-EU")
        )),
    ];
    let cfg = cimvalidation::combined_config(&files, None, None, true, false, vec![]);
    let found = validate_files(files.to_vec(), &cfg);
    let objects = |rule: &str| -> Vec<&str> {
        found
            .iter()
            .filter(|v| v.rule_id == rule)
            .map(|v| v.object_id.as_str())
            .collect()
    };
    // The list of classes has neither of the breaker's types: a result for each.
    assert_eq!(
        objects("sv:SvStatus.ConductingEquipment-valueType"),
        ["_st", "_st"]
    );
    // The SSH file does not repeat the mRID.
    assert!(objects("ido:IdentifiedObject.mRID-cardinality").contains(&"_b"));
    // The focus node is the missing object, once.
    assert_eq!(objects("sm600:All-DanglingReferences"), ["_gone"]);
}
