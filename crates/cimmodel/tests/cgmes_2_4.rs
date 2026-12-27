//! Telling CGMES 2.4.15 from what only mentions it.

use cimmodel::CimDataset;

const CIM16: &str = "http://iec.ch/TC57/2013/CIM-schema-cim16#";
const CIM100: &str = "http://iec.ch/TC57/CIM100#";

fn decode(cim: &str, body: &str) -> CimDataset {
    CimDataset::decode_str(&format!(
        r##"<rdf:RDF xmlns:cim="{cim}" xmlns:cim16="{CIM16}" xmlns:dm="http://iec.ch/TC57/61970-552/DifferenceModel/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">{body}</rdf:RDF>"##
    ))
    .unwrap()
}

const VOLTAGE: &str = r#"<cim:BaseVoltage rdf:ID="_a"/>"#;

#[test]
fn an_object_of_cim16_makes_it_2_4() {
    assert!(decode(CIM16, VOLTAGE).is_cgmes_2_4());
    // The namespace declared, or named by a value, does not.
    assert!(!decode(CIM100, VOLTAGE).is_cgmes_2_4());
}

#[test]
fn a_merged_set_tells_of_one_2_4_file() {
    let other = VOLTAGE.replace("_a", "_b");
    let mut set = decode(CIM100, VOLTAGE);
    set.merge(decode(CIM16, &other));
    assert!(set.is_cgmes_2_4());
}

#[test]
fn a_difference_model_is_told_by_its_statements() {
    let body = format!(
        r#"<dm:DifferenceModel rdf:about="urn:uuid:d"><dm:DifferenceModel.forwardDifferences rdf:parseType="Statements">{VOLTAGE}</dm:DifferenceModel.forwardDifferences></dm:DifferenceModel>"#
    );
    assert!(decode(CIM16, &body).is_cgmes_2_4());
    assert!(!decode(CIM100, &body).is_cgmes_2_4());
}
