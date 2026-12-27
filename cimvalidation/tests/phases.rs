//! The rules for a file of unbalanced data (`cimmodel::phases`).

use cimmodel::{CimDataset, phases};
use cimvalidation::{combined_config, validate_files};

fn file(profile: &str, body: &str) -> CimDataset {
    let xml = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:cim="http://iec.ch/TC57/CIM100#" xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#">
  <md:FullModel rdf:about="urn:uuid:{:08x}-0000-4000-8000-000000000000">
    <md:Model.profile>{profile}</md:Model.profile>
  </md:FullModel>
{body}
</rdf:RDF>"##,
        profile.len()
    );
    CimDataset::decode_str(&xml).unwrap()
}

/// The findings of a load of 0.09 MW, 0.03 Mvar in SSH with `ph` as its PH file.
fn findings(ph: &str) -> Vec<(String, String)> {
    let ssh = file(
        "http://iec.ch/TC57/ns/CIM/SteadyStateHypothesis-EU/3.0",
        r##"<cim:EnergyConsumer rdf:about="#_load">
          <cim:EnergyConsumer.p>0.09</cim:EnergyConsumer.p>
          <cim:EnergyConsumer.q>0.03</cim:EnergyConsumer.q>
        </cim:EnergyConsumer>"##,
    );
    let files = vec![ssh, file(phases::PROFILE, ph)];
    let cfg = combined_config(&files, None, None, false, false, Vec::new());
    assert_eq!(cfg.profiles, ["SSH", "PH"]);
    let mut out: Vec<_> = validate_files(files, &cfg)
        .into_iter()
        .filter(|v| v.rule_id.starts_with("ph:"))
        .map(|v| (v.rule_id, v.object_id))
        .collect();
    out.sort();
    out
}

fn part(phase: &str, p: &str, q: &str) -> String {
    format!(
        r##"<cim:EnergyConsumerPhase rdf:ID="_load-{phase}-{p}">
          <cim:EnergyConsumerPhase.EnergyConsumer rdf:resource="#_load"/>
          <cim:EnergyConsumerPhase.phase rdf:resource="http://iec.ch/TC57/CIM100#SinglePhaseKind.{phase}"/>
          <cim:EnergyConsumerPhase.p>{p}</cim:EnergyConsumerPhase.p>
          <cim:EnergyConsumerPhase.q>{q}</cim:EnergyConsumerPhase.q>
        </cim:EnergyConsumerPhase>"##
    )
}

fn rules(found: &[(String, String)]) -> Vec<(&str, &str)> {
    found
        .iter()
        .map(|(r, o)| (r.as_str(), o.as_str()))
        .collect()
}

#[test]
fn parts_that_add_up_are_fine() {
    let ph = part("A", "0.05", "0.02") + &part("B", "0.04", "0.01");
    assert!(findings(&ph).is_empty());
}

#[test]
fn parts_that_do_not_add_up_are_found() {
    let ph = part("A", "0.05", "0.02") + &part("B", "0.05", "0.01");
    assert_eq!(
        rules(&findings(&ph)),
        [("ph:EnergyConsumerPhase.p-sum", "_load")]
    );
}

/// A part without a power is not one of zero.
#[test]
fn an_absent_power_is_not_compared() {
    let ph = (part("A", "0.05", "0.03") + &part("B", "0.05", "0")).replacen(
        "<cim:EnergyConsumerPhase.p>0.05</cim:EnergyConsumerPhase.p>",
        "",
        1,
    );
    assert!(findings(&ph).is_empty());
}

#[test]
fn a_phase_given_twice_or_not_at_all_is_found() {
    let ph = part("A", "0.05", "0.02") + &part("A", "0.04", "0.01");
    assert_eq!(
        rules(&findings(&ph)),
        [("ph:EnergyConsumerPhase.phase-unique", "_load-A-0.04")]
    );
    let ph = part("A", "0.09", "0.03")
        .replace("EnergyConsumerPhase.phase ", "EnergyConsumerPhase.other ");
    assert_eq!(
        rules(&findings(&ph)),
        [("ph:EnergyConsumerPhase.phase-required", "_load-A-0.09")]
    );
}

/// A line of `wires`, numbered as given, and the matrix elements `at`.
fn line(wires: &[u32], at: &[(u32, u32)]) -> String {
    let mut out = format!(
        r##"<cim:ACLineSegment rdf:about="#_line"><cim:ACLineSegment.PerLengthImpedance rdf:resource="#_z"/></cim:ACLineSegment>
        <cim:PerLengthPhaseImpedance rdf:ID="_z"><cim:PerLengthPhaseImpedance.conductorCount>{}</cim:PerLengthPhaseImpedance.conductorCount></cim:PerLengthPhaseImpedance>"##,
        wires.len()
    );
    for (number, phase) in wires.iter().zip(["A", "B", "C"]) {
        out += &format!(
            r##"<cim:ACLineSegmentPhase rdf:ID="_line-{phase}">
              <cim:ACLineSegmentPhase.ACLineSegment rdf:resource="#_line"/>
              <cim:ACLineSegmentPhase.phase rdf:resource="http://iec.ch/TC57/CIM100#SinglePhaseKind.{phase}"/>
              <cim:ACLineSegmentPhase.sequenceNumber>{number}</cim:ACLineSegmentPhase.sequenceNumber>
            </cim:ACLineSegmentPhase>"##
        );
    }
    for (i, (row, column)) in at.iter().enumerate() {
        out += &format!(
            r##"<cim:PhaseImpedanceData rdf:ID="_z-{i}">
              <cim:PhaseImpedanceData.PhaseImpedance rdf:resource="#_z"/>
              <cim:PhaseImpedanceData.row>{row}</cim:PhaseImpedanceData.row>
              <cim:PhaseImpedanceData.column>{column}</cim:PhaseImpedanceData.column>
            </cim:PhaseImpedanceData>"##
        );
    }
    out
}

#[test]
fn a_matrix_has_its_lower_triangle_once() {
    let complete = ("ph:PerLengthPhaseImpedance-complete", "_z");
    let found = |at: &[(u32, u32)]| findings(&line(&[1, 2], at));
    assert!(found(&[(1, 1), (2, 1), (2, 2)]).is_empty());
    assert_eq!(rules(&found(&[(1, 1), (2, 2)])), [complete]);
    assert_eq!(rules(&found(&[(1, 1), (2, 1), (2, 1), (2, 2)])), [complete]);
    // In the upper triangle: one outside, and one missing.
    assert_eq!(
        rules(&found(&[(1, 1), (1, 2), (2, 2)])),
        [complete, complete]
    );
}

#[test]
fn a_lines_phases_are_the_rows_of_its_matrix() {
    let at = [(1, 1), (2, 1), (2, 2)];
    assert!(findings(&line(&[2, 1], &at)).is_empty());
    assert_eq!(
        rules(&findings(&line(&[1, 3], &at))),
        [("ph:ACLineSegmentPhase.sequenceNumber-matrix", "_line")]
    );
}
