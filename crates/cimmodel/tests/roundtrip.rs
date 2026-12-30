use std::path::Path;

use cimmodel::CimDataset;
use cimmodel::convert::{
    dataset_from_json, dataset_to_json, dataset_to_xml, dataset_to_xml_for_profile,
};

fn test_xml_path() -> &'static Path {
    Path::new("../../testdata/test_003.xml")
}

#[test]
fn json_shape() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let json = dataset_to_json(&ds);
    let map = json.as_object().expect("root is object");

    // N0 is a TopologicalNode with name "N0"; keys are the attributes' `Class.attr`.
    let n0 = &map["N0"];
    assert_eq!(n0["_type"].as_str().unwrap(), "TopologicalNode");
    assert_eq!(n0["id"].as_str().unwrap(), "N0");
    assert_eq!(n0["IdentifiedObject.name"].as_str().unwrap(), "N0");

    // A reference is a plain string: the referenced mRID.
    let t = &map["Terminal.N0"];
    assert_eq!(t["_type"].as_str().unwrap(), "Terminal");
    assert_eq!(t["Terminal.TopologicalNode"].as_str().unwrap(), "N0");
}

#[test]
fn json_to_dataset_mrid_set() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let original_mrids: std::collections::HashSet<&str> =
        ds.entries.keys().map(String::as_str).collect();

    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json failed");

    let round_trip_mrids: std::collections::HashSet<&str> =
        ds2.entries.keys().map(String::as_str).collect();

    assert_eq!(
        original_mrids, round_trip_mrids,
        "MRID set must survive JSON round-trip"
    );
}

#[test]
fn xml_round_trip_mrid_count() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let original_count = ds.entries.len();

    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json failed");
    let xml = dataset_to_xml(&ds2).expect("to_xml failed");

    let ds3 = CimDataset::decode_str(&xml).expect("decode round-trip XML failed");
    assert_eq!(
        ds3.entries.len(),
        original_count,
        "entry count must survive XML round-trip"
    );
}

#[test]
fn xml_output_structure() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let xml = dataset_to_xml(&ds2).expect("to_xml");

    assert!(xml.contains("xmlns:cim="), "must declare cim namespace");
    assert!(xml.contains("rdf:about="), "must use rdf:about for MRIDs");
    assert!(
        xml.contains("rdf:resource="),
        "must use rdf:resource for references"
    );
}

#[test]
fn numeric_fields_are_numbers() {
    let eq_path = Path::new("../../testdata/test_sparql_EQ_001.xml");
    if !eq_path.exists() {
        return; // skip if testdata not present
    }
    let ds = CimDataset::decode_file(eq_path).expect("decode failed");
    let json = dataset_to_json(&ds);
    let map = json.as_object().expect("root is object");

    // BaseVoltage should have a numeric nominalVoltage field
    for (_mrid, obj) in map {
        if obj["_type"].as_str() == Some("BaseVoltage") {
            if let Some(v) = obj.get("nominal_voltage") {
                assert!(v.is_number(), "nominalVoltage must be a number, got {v}");
            }
            break;
        }
    }
}

// ── Profile-aware XML tests ──────────────────────────────────────────────────
//
// test_003.xml contains:
//   - Terminal.N0  (Terminal, EQ-primary, has Terminal.TopologicalNode → TP attr)
//   - N0           (TopologicalNode, TP-primary: the TP RDFS declares it concrete, the SV RDFS
//                   only references it; has IdentifiedObject.name)

#[test]
fn profile_tp_defines_topological_node_and_references_terminal() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let xml = dataset_to_xml_for_profile(&ds2, "TP").expect("to_xml_for_profile failed");

    // Terminal is EQ-primary, so it appears as secondary in TP → rdf:about
    assert!(
        xml.contains("rdf:about=\"#Terminal.N0\""),
        "Terminal should use rdf:about in TP output, got:\n{xml}"
    );
    // Terminal.TopologicalNode is TP-primary → must appear
    assert!(
        xml.contains("Terminal.TopologicalNode"),
        "TP output must include Terminal.TopologicalNode, got:\n{xml}"
    );
    // TopologicalNode is defined in TP (concrete there, only referenced from SV) → rdf:ID
    assert!(
        xml.contains("rdf:ID=\"N0\"") && !xml.contains("rdf:about=\"#N0\""),
        "TP output must define TopologicalNode N0 with rdf:ID, got:\n{xml}"
    );
}

#[test]
fn profile_tp_names_only_the_topological_node() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let xml = dataset_to_xml_for_profile(&ds2, "TP").expect("to_xml_for_profile failed");

    // The defining element carries its IdentifiedObject attributes; secondary
    // elements (the Terminal) only their TP-primary ones.
    assert_eq!(
        xml.matches("IdentifiedObject.name").count(),
        2, // opening and closing tag of N0's name
        "TP output must name N0 and nothing else, got:\n{xml}"
    );
}

#[test]
fn profile_eq_skips_tp_only_terminal() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let xml = dataset_to_xml_for_profile(&ds2, "EQ").expect("to_xml_for_profile failed");

    // Terminal.N0 in this fixture only has Terminal.TopologicalNode (TP-primary attr)
    // → no EQ-relevant fields → the element is skipped entirely
    assert!(
        !xml.contains("Terminal.N0"),
        "EQ output must skip Terminal.N0 (no EQ fields), got:\n{xml}"
    );
}

#[test]
fn profile_sv_does_not_define_topological_node() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let xml = dataset_to_xml_for_profile(&ds2, "SV").expect("to_xml_for_profile failed");

    // SV only references TopologicalNodes (SvVoltage.TopologicalNode, ...); N0 has no
    // SV-primary fields, so SV output must not define it.
    assert!(
        !xml.contains("rdf:ID=\"N0\""),
        "SV output must not define TopologicalNode N0, got:\n{xml}"
    );
}

/// SSH states `Equipment.inService` for equipment defined in EQ (lines, switches,
/// transformers) as `<cim:Equipment rdf:about=...>`. Encoding an SSH-only dataset must
/// keep them references: SSH does not define that equipment.
#[test]
fn smallgrid_ssh_equipment_stays_a_reference() {
    let ssh = Path::new(
        "../../testdata/CGMES-Test-Configurations/v3.0/SmallGrid/SmallGrid-Merged/SmallGrid_SSH.xml",
    );
    if !ssh.exists() {
        return; // skip if the submodule is not checked out
    }
    let source = std::fs::read_to_string(ssh).unwrap();
    let referenced = source.matches("<cim:Equipment rdf:about=").count();
    assert!(referenced > 0);

    let ds = CimDataset::decode_file(ssh).expect("decode failed");
    let xml = dataset_to_xml_for_profile(&ds, "SSH").expect("to_xml_for_profile failed");
    assert_eq!(xml.matches("<cim:Equipment rdf:about=").count(), referenced);
    assert_eq!(xml.matches("<cim:Equipment rdf:ID=").count(), 0);
}

/// A real conformity fixture: decoding and re-encoding TP must keep every
/// TopologicalNode as a definition (rdf:ID, mRID, name), as the source has them.
#[test]
fn smallgrid_tp_round_trip_keeps_topological_nodes() {
    let dir = Path::new("../../testdata/CGMES-Test-Configurations/v3.0/SmallGrid/SmallGrid-Merged");
    let tp = dir.join("SmallGrid_TP.xml");
    if !tp.exists() {
        return; // skip if the submodule is not checked out
    }
    let source = std::fs::read_to_string(&tp).unwrap();
    let defined = source.matches("<cim:TopologicalNode rdf:ID=").count();
    assert!(defined > 0);

    let files: Vec<_> = ["EQ", "SSH", "TP", "SV"]
        .iter()
        .map(|p| dir.join(format!("SmallGrid_{p}.xml")))
        .collect();
    let mut ds = CimDataset::decode_file(&files[0]).expect("decode failed");
    for f in &files[1..] {
        ds.merge(CimDataset::decode_file(f).expect("decode failed"));
    }
    let xml = dataset_to_xml_for_profile(&ds, "TP").expect("to_xml_for_profile failed");

    assert_eq!(xml.matches("<cim:TopologicalNode rdf:ID=").count(), defined);
    assert_eq!(xml.matches("<cim:TopologicalNode rdf:about=").count(), 0);
    let tn_blocks: Vec<&str> = xml.split("<cim:TopologicalNode rdf:ID=").skip(1).collect();
    assert!(tn_blocks.iter().all(|b| {
        let block = &b[..b.find("</cim:TopologicalNode>").unwrap()];
        block.contains("IdentifiedObject.mRID") && block.contains("IdentifiedObject.name")
    }));
}

#[test]
fn profile_sv_xml_parses_back() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let xml = dataset_to_xml_for_profile(&ds2, "SV").expect("to_xml_for_profile failed");

    CimDataset::decode_str(&xml).expect("SV profile XML must be parseable");
}

#[test]
fn an_unknown_profile_is_an_error() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let err = dataset_to_xml_for_profile(&ds, "UNKNOWN_PROFILE")
        .expect_err("an unknown code must not export");
    assert!(err.to_string().contains("UNKNOWN_PROFILE"), "{err}");
}

// ── FullModel header preservation ────────────────────────────────────────────
//
// PST_Type3_EQ.xml (from CGMES-Test-Configurations) has a real <md:FullModel> header
// with rdf:about="urn:uuid:7b5b1bad-bc28-644c-8416-bc3125789aa3" and a full set of
// Model.* fields, whose Model.profile matches PROFILE_URIS["EQ"] exactly.

fn pst_eq_path() -> &'static Path {
    Path::new(
        "../../testdata/CGMES-Test-Configurations/v3.0/PST/PST_PhaseTapChangerTable_Type3/PST_Type3_EQ.xml",
    )
}

#[test]
fn full_model_header_preserved_when_present() {
    if !pst_eq_path().exists() {
        return; // skip if submodule not initialized
    }
    let ds = CimDataset::decode_file(pst_eq_path()).expect("decode failed");
    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let xml = dataset_to_xml_for_profile(&ds2, "EQ").expect("to_xml_for_profile failed");

    assert!(
        xml.contains("rdf:about=\"urn:uuid:7b5b1bad-bc28-644c-8416-bc3125789aa3\""),
        "must reuse the original FullModel rdf:about, got:\n{xml}"
    );
    assert!(
        xml.contains("<md:Model.scenarioTime>2021-05-03T05:00:00Z</md:Model.scenarioTime>"),
        "must reuse the original Model.scenarioTime, got:\n{xml}"
    );
    assert!(
        xml.contains("<md:Model.version>1</md:Model.version>"),
        "must reuse the original Model.version, got:\n{xml}"
    );
    assert!(
        !xml.contains("urn:uuid:cimoxide-EQ"),
        "must not fall back to the synthetic header when a real one is present, got:\n{xml}"
    );
}

/// Every property the Header profile makes mandatory (IEC 61970-552, 1..1 or 1..n).
const MANDATORY_HEADER_FIELDS: [&str; 6] = [
    "created",
    "description",
    "modelingAuthoritySet",
    "profile",
    "scenarioTime",
    "version",
];

fn header_of(xml: &str) -> &str {
    let start = xml.find("<md:FullModel").expect("no FullModel header");
    let end = xml[start..]
        .find("</md:FullModel>")
        .expect("unterminated header")
        + start;
    &xml[start..end]
}

fn assert_valid_header(xml: &str) {
    let header = header_of(xml);
    for field in MANDATORY_HEADER_FIELDS {
        assert!(
            header.contains(&format!("<md:Model.{field}>")),
            "header must carry mandatory Model.{field}, got:\n{header}"
        );
    }
    let urn = header
        .split("rdf:about=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap();
    let uuid = urn
        .strip_prefix("urn:uuid:")
        .expect("model id must be a urn:uuid");
    let groups: Vec<usize> = uuid.split('-').map(str::len).collect();
    assert_eq!(
        groups,
        [8, 4, 4, 4, 12],
        "model id must be a UUID, got {urn}"
    );
    assert!(
        uuid.chars().all(|c| c == '-' || c.is_ascii_hexdigit()),
        "model id must be a UUID, got {urn}"
    );
}

#[test]
fn full_model_header_synthesized_when_absent() {
    if !pst_eq_path().exists() {
        return; // skip if submodule not initialized
    }
    // This dataset only has an EQ-profile FullModel entry, so requesting SSH must
    // synthesize a header rather than reuse the EQ one, taking the scenario time and
    // modelling authority from it.
    let ds = CimDataset::decode_file(pst_eq_path()).expect("decode failed");
    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let xml = dataset_to_xml_for_profile(&ds2, "SSH").expect("to_xml_for_profile failed");

    assert_valid_header(&xml);
    let header = header_of(&xml);
    assert!(
        !header.contains("7b5b1bad-bc28-644c-8416-bc3125789aa3"),
        "must not reuse the EQ FullModel's mrid for the SSH header, got:\n{header}"
    );
    assert!(
        header.contains("<md:Model.scenarioTime>2021-05-03T05:00:00Z</md:Model.scenarioTime>"),
        "must take scenarioTime from the dataset's EQ header, got:\n{header}"
    );
    assert!(
        header.contains("SteadyStateHypothesis-EU/3.0</md:Model.profile>"),
        "must declare the SSH profile, got:\n{header}"
    );
    CimDataset::decode_str(&xml).expect("SSH profile XML must be parseable");
}

#[test]
fn full_model_header_synthesized_without_any_header() {
    // test_003.xml has no FullModel at all: every mandatory value falls back to a placeholder.
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let xml = dataset_to_xml_for_profile(&ds, "TP").expect("to_xml_for_profile failed");

    assert_valid_header(&xml);
    let header = header_of(&xml);
    assert!(header.contains("<md:Model.scenarioTime>1970-01-01T00:00:00Z</md:Model.scenarioTime>"));
    assert!(header.contains(
        "<md:Model.modelingAuthoritySet>urn:cimoxide:unknown-modeling-authority-set</md:Model.modelingAuthoritySet>"
    ));
}

#[test]
fn synthesized_header_id_is_deterministic_and_per_profile() {
    let ds = CimDataset::decode_file(test_xml_path()).expect("decode failed");
    let id = |profile: &str| {
        let xml = dataset_to_xml_for_profile(&ds, profile).expect("to_xml_for_profile failed");
        header_of(&xml).split('"').nth(1).unwrap().to_string()
    };
    assert_eq!(
        id("TP"),
        id("TP"),
        "same dataset and profile must give the same model id"
    );
    assert_ne!(
        id("TP"),
        id("SV"),
        "each profile of a dataset is its own model"
    );
}

// ── Namespace prefixes and the EQBD profile ──────────────────────────────────
//
// These use the FullGrid boundary file from the CGMES-Test-Configurations submodule, which
// is the only fixture carrying eu:-namespaced classes and attributes. The decoder is
// namespace-blind (`local_name()` maps eu:X and cim:X to the same key), so no round-trip
// assertion can catch a wrong prefix — these check the emitted text directly.

fn eqbd_path() -> &'static Path {
    Path::new(
        "../../testdata/CGMES-Test-Configurations/v3.0/FullGrid/FullGrid-Merged/FullGrid_EQBD.xml",
    )
}

fn decode_eqbd() -> CimDataset {
    let path = eqbd_path();
    assert!(
        path.exists(),
        "missing {} — run `git submodule update --init`",
        path.display()
    );
    CimDataset::decode_file(path).expect("decode failed")
}

/// `eu:` classes and attributes must keep their own namespace, and a `cim:` attribute on the
/// very same element must keep its own. The prefix is per field, never inherited.
#[test]
fn eu_namespace_is_preserved() {
    let ds = decode_eqbd();
    let xml = dataset_to_xml_for_profile(&ds, "EQBD").expect("to_xml_for_profile failed");

    assert!(
        xml.contains("<eu:BoundaryPoint "),
        "eu: class prefix lost:\n{xml}"
    );
    assert!(
        !xml.contains("<cim:BoundaryPoint "),
        "eu: class written as cim:"
    );

    assert!(
        xml.contains("<eu:BoundaryPoint.toEndName>"),
        "eu: attribute prefix lost"
    );
    assert!(
        !xml.contains("<cim:BoundaryPoint.toEndName>"),
        "eu: attribute leaked into the cim: namespace"
    );
    assert!(
        xml.contains("<eu:IdentifiedObject.shortName>"),
        "eu: attribute on a cim: class lost its prefix"
    );

    // ...while cim: attributes on those same eu: elements stay cim:.
    assert!(
        xml.contains("<cim:IdentifiedObject.description>"),
        "cim: attribute wrongly moved out of the cim: namespace"
    );
}

/// Real CGMES writes enum values as absolute IRIs, not local fragments.
#[test]
fn enum_values_are_absolute_iris() {
    let ds = CimDataset::decode_file(Path::new(
        "../../testdata/CGMES-Test-Configurations/v3.0/FullGrid/FullGrid-Merged/FullGrid_EQ.xml",
    ))
    .expect("decode failed");
    let xml = dataset_to_xml_for_profile(&ds, "EQ").expect("to_xml_for_profile failed");

    assert!(
        xml.contains("rdf:resource=\"http://iec.ch/TC57/CIM100#UnitSymbol."),
        "enum value should be an absolute IRI"
    );
    assert!(
        !xml.contains("rdf:resource=\"#UnitSymbol."),
        "enum value still written as a local fragment"
    );
    // Ordinary MRID references keep the local fragment form.
    assert!(
        xml.contains("rdf:resource=\"#"),
        "MRID references should stay local"
    );
}

/// EQBD is the dominant origin of no attribute, so the secondary-element rule selected
/// nothing and the whole profile exported as a bare header.
#[test]
fn eqbd_exports_its_elements() {
    let ds = decode_eqbd();
    let xml = dataset_to_xml_for_profile(&ds, "EQBD").expect("to_xml_for_profile failed");
    let ds2 = cimmodel::CimDataset::decode_str(&xml).expect("re-decode failed");

    assert_eq!(
        ds2.entries.len(),
        ds.entries.len(),
        "EQBD round-trip lost entries: {} -> {}",
        ds.entries.len(),
        ds2.entries.len()
    );
    assert_eq!(
        ds2.by_type.get("BoundaryPoint").map_or(0, Vec::len),
        ds.by_type.get("BoundaryPoint").map_or(0, Vec::len),
    );
    // Real boundary files define their objects outright — all rdf:ID, no rdf:about.
    assert!(
        xml.contains("rdf:ID="),
        "EQBD elements should be definitions"
    );
    assert!(
        !xml.contains("rdf:about=\"#"),
        "EQBD should not emit references"
    );
}

/// The EQBD fallback must stay inert for every other profile: they are each the dominant
/// origin of at least one attribute, so their existing behaviour is untouched.
#[test]
fn every_profile_round_trips_its_own_file() {
    let base = Path::new("../../testdata/CGMES-Test-Configurations/v3.0/FullGrid/FullGrid-Merged");
    if !base.exists() {
        panic!(
            "missing {} — run `git submodule update --init`",
            base.display()
        );
    }
    for profile in ["EQ", "SSH", "TP", "SV", "OP", "SC", "EQBD"] {
        let path = base.join(format!("FullGrid_{profile}.xml"));
        let ds = CimDataset::decode_file(&path).expect("decode failed");
        let xml = dataset_to_xml_for_profile(&ds, profile).expect("encode failed");
        let ds2 = cimmodel::CimDataset::decode_str(&xml).expect("re-decode failed");
        assert_eq!(
            ds2.entries.len(),
            ds.entries.len(),
            "{profile}: {} entries in, {} out",
            ds.entries.len(),
            ds2.entries.len()
        );
    }
}

/// Elements inserted after decoding carry no history, so routing has to come from the
/// schema. The JSON hop rebuilds every element from JSON, telling references from text by
/// the class table, exercising that path.
#[test]
fn json_hop_exports_identically() {
    let ds = decode_eqbd();
    let direct = dataset_to_xml_for_profile(&ds, "EQBD").expect("encode failed");

    let json = serde_json::to_string(&dataset_to_json(&ds)).expect("serialize");
    let ds2 = dataset_from_json(&json).expect("from_json");
    let via_json = dataset_to_xml_for_profile(&ds2, "EQBD").expect("encode failed");

    assert_eq!(direct, via_json, "JSON round-trip changed the EQBD export");
}

// ── Equipment.inService for equipment SSH does not list ─────────────────────
//
// CGMES 3.0 states it as `<cim:Equipment rdf:about=...>` in SSH for lines, transformers,
// busbar sections, ... SmallGrid has 314 such statements, 5 of them `false`.

fn smallgrid(profile: &str) -> std::path::PathBuf {
    Path::new("../../testdata/CGMES-Test-Configurations/v3.0/SmallGrid/SmallGrid-Merged")
        .join(format!("SmallGrid_{profile}.xml"))
}

fn in_service_statements(xml: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = xml
        .split("<cim:Equipment rdf:about=\"")
        .skip(1)
        .map(|b| {
            let id = b[..b.find('"').unwrap()]
                .trim_start_matches('#')
                .to_string();
            let v = b.split("<cim:Equipment.inService>").nth(1).unwrap();
            (id, v[..v.find('<').unwrap()].to_string())
        })
        .collect();
    out.sort();
    out
}

#[test]
fn ssh_keeps_equipment_in_service_of_eq_equipment() {
    if !smallgrid("SSH").exists() {
        return; // skip if the submodule is not checked out
    }
    let source = in_service_statements(&std::fs::read_to_string(smallgrid("SSH")).unwrap());
    assert_eq!(source.len(), 314);
    assert!(source.iter().any(|(_, v)| v == "false"));

    let eq = smallgrid("EQ");
    let ssh = smallgrid("SSH");
    let ds = CimDataset::decode_files(&[eq.as_path(), ssh.as_path()]).expect("decode failed");
    let xml = dataset_to_xml_for_profile(&ds, "SSH").expect("to_xml_for_profile failed");
    assert_eq!(
        in_service_statements(&xml),
        source,
        "every statement, with its value, must survive"
    );
    CimDataset::decode_str(&xml).expect("SSH output must parse");
}

#[test]
fn shared_attributes_are_not_carried_into_other_profiles() {
    if !smallgrid("TP").exists() {
        return;
    }
    // IdentifiedObject.name exists in many profiles: it stays with the element's own class
    // (TopologicalNode names are not restated in EQ).
    let paths: Vec<std::path::PathBuf> = ["EQ", "SSH", "TP"].iter().map(|p| smallgrid(p)).collect();
    let refs: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();
    let ds = CimDataset::decode_files(&refs).expect("decode failed");
    let eq = dataset_to_xml_for_profile(&ds, "EQ").expect("to_xml_for_profile failed");
    assert!(!eq.contains("<cim:IdentifiedObject rdf:about="));
    assert!(!eq.contains("<cim:Equipment rdf:about="));
}

// ── Headers that declare several profiles ───────────────────────────────────

/// MicroGrid's EQ file declares CoreEquipment and ShortCircuit, and has both in one file.
#[test]
fn a_header_with_several_profiles_gets_the_content_of_all() {
    let dir = Path::new(
        "../../testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase/MicroGrid-BE-MAS",
    );
    let file = |code: &str| dir.join(format!("20210325T1530Z_1D_BE_{code}_001.xml"));
    let source = CimDataset::decode_file(&file("EQ")).expect("decode failed");
    let paths = ["EQ", "SSH", "TP", "SV"].map(file);
    let merged =
        CimDataset::decode_files(&paths.each_ref().map(|p| p.as_path())).expect("decode failed");

    let eq = dataset_to_xml_for_profile(&merged, "EQ").expect("encode failed");
    let again = CimDataset::decode_str(&eq).expect("re-decode failed");
    assert_eq!(dataset_to_json(&again), dataset_to_json(&source));
    assert!(eq.contains("<cim:ACLineSegment.r0>"));
    // The lines are defined here, not only described.
    assert!(!eq.contains("<cim:ACLineSegment rdf:about="));

    let sc = dataset_to_xml_for_profile(&merged, "SC").expect("encode failed");
    assert_eq!(sc, eq, "one header, one document");
    let ssh = dataset_to_xml_for_profile(&merged, "SSH").expect("encode failed");
    assert!(!ssh.contains("ACLineSegment.r0"));
}

/// Without a header that says so, the short-circuit data stays out of the EQ file.
#[test]
fn a_header_with_one_profile_gets_the_content_of_one() {
    let base = Path::new("../../testdata/CGMES-Test-Configurations/v3.0/FullGrid/FullGrid-Merged");
    let paths = ["EQ", "SC"].map(|p| base.join(format!("FullGrid_{p}.xml")));
    let ds =
        CimDataset::decode_files(&paths.each_ref().map(|p| p.as_path())).expect("decode failed");
    let eq = dataset_to_xml_for_profile(&ds, "EQ").expect("encode failed");
    let sc = dataset_to_xml_for_profile(&ds, "SC").expect("encode failed");
    assert!(!eq.contains("ACLineSegment.r0>"));
    assert!(sc.contains("ACLineSegment.r0>"));
}
