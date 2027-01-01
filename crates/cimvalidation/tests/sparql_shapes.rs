//! The profiles' SPARQL constraints, run as written, against cimoxide's hand-written rules.
//!
//! Both run on the hand-written rules' fixtures and on the CGMES conformance sets, and their
//! findings are compared by rule and object. A rule where they differ fails the test unless
//! [`KNOWN`] gives the reason, and an entry that no longer differs fails it too, so the table
//! stays the list of what is true.

#![cfg(feature = "sparql-shapes")]

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use cimmodel::CimDataset;
use cimvalidation::sparql_shapes::{self, SparqlRules};

/// Where the two differ, and why. `true` marks a difference only RealGrid or FullGrid shows.
const KNOWN: &[(&str, bool, &str)] = &[
    // The query cannot report what its description says.
    (
        "svs456:SvVoltage.v-absoluteLimit",
        false,
        "reads cim:SvVoltage.ToplogicalNode (sic), which no data carries",
    ),
    (
        "svs456:SvVoltage.v-limits",
        false,
        "reads cim:SvVoltage.ToplogicalNode (sic), which no data carries",
    ),
    (
        "sshn301:TapChanger.step-valueType",
        false,
        "a whole number is tested as STRENDS(str(?value), \".\"), which no number meets",
    ),
    (
        "sshn456:ShuntCompensator.sections-value",
        false,
        "a whole number is tested as STRENDS(str(?value), \".\"), which no number meets",
    ),
    (
        "sshn456:TapChanger.step-value",
        false,
        "a whole number is tested as STRENDS(str(?value), \".\"), which no number meets",
    ),
    (
        "svs456:SvShuntCompensatorSections.sections-value",
        false,
        "a whole number is tested as STRENDS(str(?value), \".\"), which no number meets",
    ),
    (
        "svs456:SvTapStep.position-value",
        false,
        "a whole number is tested as STRENDS(str(?value), \".\"), which no number meets",
    ),
    (
        "equ:OperationalLimitType.isInfiniteDuration-usage",
        false,
        "requires the path's value, then filters on there being none",
    ),
    (
        "eq600:ReactiveCapabilityCurve-units",
        false,
        "requires a y2Unit, then filters on there being none",
    ),
    (
        "all600:All-GENC5",
        false,
        "filters on an id longer than 59 characters that is also empty",
    ),
    (
        "all600:Float-specialValues",
        false,
        "tests isLiteral($this), and $this is the placeholder node cim:FloatSpecialValues",
    ),
    (
        "equ:Terminal.phases-consistencyConnectivityNode",
        false,
        "groups by the terminal it counts, so HAVING (?terms>1) never holds",
    ),
    (
        "tpn301:Terminal.phases-consistencyTopologicalNode",
        false,
        "groups by the terminal it counts, so HAVING (?terms>1) never holds",
    ),
    (
        "tpn456:Switch-sameTopologicalNode",
        false,
        "requires both terminals' ConnectivityNodes even where it compares their \
         TopologicalNodes",
    ),
    (
        "sm600:SvTapStep.position-SV__4",
        true,
        "steps cim:TransformerEnd.PowerTransformer, which CGMES 3.0 does not define",
    ),
    (
        "opn452:Measurement.Terminal-requiredCases",
        false,
        "checks only measurements whose equipment has a terminal numbered 1",
    ),
    (
        "eq452:VsCapabilityCurve-VsCapabilityCurveCount",
        false,
        "its HAVING tests a count that only the SELECT names and so is not bound there",
    ),
    (
        "equ:ACDCTerminal.sequenceNumber-numbering",
        false,
        "its HAVING tests a count that only the SELECT names and so is not bound there",
    ),
    (
        "equ:LimitKind.patl-numberOfLimitType",
        false,
        "its HAVING tests a count that only the SELECT names and so is not bound there, so it does not see a second limit",
    ),
    (
        "eq452:SynchronousMachine-reactiveLimits",
        false,
        "joins the curve's points also in its case of a machine without a curve",
    ),
    (
        "svs456:SvPowerFlow.p-synchronousMachine",
        false,
        "reports the machine, and asks for the unit's limits also where a curve is given",
    ),
    (
        "svs456:SvPowerFlow.q-synchronousMachine",
        false,
        "reports the machine; the hand-written rule its SvPowerFlow",
    ),
    (
        "tpn600:Terminal-EXCH8TopologicalNode",
        false,
        "does not accept a TopologicalNode reached through the ConnectivityNode",
    ),
    // Topology read through ConnectivityNodes only: bus-branch data has none.
    (
        "sm600:SvShuntCompensatorSections-SV__4",
        false,
        "reaches islands only through ConnectivityNodes; the fixture is bus-branch",
    ),
    (
        "sm600:SvStatus-SV__4",
        false,
        "reaches islands only through ConnectivityNodes; the fixture is bus-branch",
    ),
    (
        "svs456:SvPowerFlow-instance",
        false,
        "reaches islands only through ConnectivityNodes; the fixture is bus-branch",
    ),
    (
        "sm6002:RegulatingControl-point",
        false,
        "reaches islands only through ConnectivityNodes; the fixture is bus-branch",
    ),
    (
        "sm456:Model-angleReference",
        false,
        "counts the model's reference machines regardless of its IGMs, so a merged model \
         with one per IGM fails it, and reaches islands only through ConnectivityNodes",
    ),
    // The same check, read differently.
    (
        "com:All-DanglingReferences",
        false,
        "reports the missing object; the hand-written rule each NC element that refers to it",
    ),
    (
        "sm600:All-DanglingReferences",
        false,
        "reports the missing object; the hand-written rule each CGMES element that refers to it",
    ),
    (
        "eq600:GeographicalRegion-EQ__4",
        false,
        "counts the regions of the whole model; the hand-written rule those of each EQ file",
    ),
    (
        "sv456:TopologicalIsland-instance",
        false,
        "counts the islands of the whole model; the hand-written rule those of each SV file",
    ),
    (
        "sm6002:RegulatingControl-samePoint",
        false,
        "reports the TopologicalNode; the hand-written rule each control on it, the \
         query's ?rcfail",
    ),
    (
        "dyn457:TurbineGovernorDynamics-mbaseEquation",
        false,
        "its file is NotSolvedMAS, so it runs on unsolved models only; the hand-written \
         rule in either state",
    ),
    (
        "eq600:Substation-count",
        false,
        "the hand-written rule counts per EQ file, the query over the union of the model",
    ),
    (
        "all600:All-GENC1",
        false,
        "its HAVING tests ?counts, which only the SELECT names and so is not bound there",
    ),
];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
}

fn rules() -> SparqlRules {
    sparql_shapes::from_dirs(&[root().join("CGMES-AP"), root().join("NC-AP")])
        .expect("reading the profiles")
}

/// Objects found, each as `run|object`, so a finding of one run does not stand in for
/// another's, and how often.
type Objects = BTreeMap<String, usize>;

/// The findings, by rule: hand-written and SPARQL.
type Findings = BTreeMap<String, (Objects, Objects)>;

fn compare(
    run: &str,
    per_file: &[CimDataset],
    cfg: &cimvalidation::Config,
    rules: &SparqlRules,
    hand: Vec<cimvalidation::Violation>,
    into: &mut Findings,
) {
    let ids: HashSet<&str> = rules
        .rules
        .iter()
        .map(|r| r.constraint.rule_id.as_str())
        .collect();
    let severities: BTreeMap<&str, &str> = (rules.rules.iter())
        .map(|r| (&*r.constraint.rule_id, &*r.constraint.severity))
        .collect();
    for v in &hand {
        if let Some(severity) = severities.get(v.rule_id.as_str()) {
            assert_eq!(v.severity, *severity, "{}", v.rule_id);
        }
    }
    let report = sparql_shapes::validate_files(per_file, cfg, rules);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    for v in hand
        .into_iter()
        .filter(|v| ids.contains(v.rule_id.as_str()))
    {
        let hand = &mut into.entry(v.rule_id).or_default().0;
        *hand.entry(format!("{run}|{}", v.object_id)).or_default() += 1;
    }
    for (_, v) in report.violations {
        let sparql = &mut into.entry(v.rule_id).or_default().1;
        *sparql.entry(format!("{run}|{}", v.object_id)).or_default() += 1;
    }
}

/// A file without a header.
fn cim(body: &str) -> CimDataset {
    CimDataset::decode_str(&format!(
        r##"<rdf:RDF xmlns:cim="http://iec.ch/TC57/CIM100#" xmlns:eu="http://iec.ch/TC57/CIM100-European#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">{body}</rdf:RDF>"##
    ))
    .unwrap()
}

/// The hand-written rules' fixtures, each a model of its own, unsolved and solved. A fixture
/// without a header takes its profile from its name (`test_sparql_EQ_001` → `EQ`).
/// `retyped` adds a file that types every object again as `cim:Equipment`, as SSH files do:
/// some queries give a row for each type.
fn fixtures(rules: &SparqlRules, strict: bool, retyped: bool, into: &mut Findings) {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(root().join("testdata"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().is_some_and(|x| x == "xml") && !p.to_string_lossy().ends_with(".out.xml")
        })
        .collect();
    paths.sort();
    for path in paths {
        let Ok(ds) = CimDataset::decode_file(&path) else {
            continue;
        };
        let mut set = vec![ds];
        if retyped {
            let about: String = (set[0].entries.values())
                .filter(|e| !e.type_name().starts_with("nc:") && e.type_name() != "FullModel")
                .map(|e| format!(r##"<cim:Equipment rdf:about="#{}"/>"##, e.mrid()))
                .collect();
            set.push(cim(&about));
        }
        for solved in [false, true] {
            let mut cfg =
                cimvalidation::combined_config(&set, None, Some(solved), true, false, vec![]);
            cfg.strict = strict;
            if cfg.profiles.is_empty() {
                let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
                cfg.profiles = stem
                    .split('_')
                    .nth(2)
                    .map(String::from)
                    .into_iter()
                    .collect();
            }
            let hand = if retyped {
                cfg.undeclared_profiles = cfg.profiles.clone();
                cimvalidation::validate_files(set.clone(), &cfg)
            } else {
                let mut hand = Vec::new();
                for profile in &cfg.profiles {
                    hand.extend(cimvalidation::validate_profile_local(
                        &set[0], profile, &cfg,
                    ));
                }
                hand.extend(cimvalidation::validate_crossprofile(&set[0], &cfg));
                hand
            };
            let run = format!(
                "{} solved={solved} retyped={retyped}",
                path.file_name().unwrap().to_string_lossy()
            );
            compare(&run, &set, &cfg, rules, hand, into);
        }
    }
}

/// A conformance set, every file of its directory, with the configuration its headers give.
fn conformance(set: &str, rules: &SparqlRules, strict: bool, into: &mut Findings) {
    let dir = root()
        .join("testdata/CGMES-Test-Configurations/v3.0")
        .join(set);
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "xml"))
        .collect();
    paths.sort();
    let per_file: Vec<CimDataset> = paths
        .iter()
        .map(|p| CimDataset::decode_file(p).unwrap())
        .collect();
    let mut cfg = cimvalidation::combined_config(&per_file, None, None, true, false, vec![]);
    cfg.strict = strict;
    let hand = cimvalidation::validate_files(per_file.clone(), &cfg);
    compare(set, &per_file, &cfg, rules, hand, into);
}

/// The rules where the two differ.
fn differing(findings: &Findings) -> BTreeSet<&str> {
    findings
        .iter()
        .filter(|(_, (hand, sparql))| !hand.keys().eq(sparql.keys()))
        .map(|(rule, _)| rule.as_str())
        .collect()
}

fn check(findings: &Findings, large: bool) {
    let differ = differing(findings);
    let known: BTreeSet<&str> = KNOWN.iter().map(|(r, _, _)| *r).collect();
    let new: Vec<String> = differ
        .iter()
        .filter(|r| !known.contains(*r))
        .map(|r| {
            let (hand, sparql) = &findings[*r];
            format!(
                "{r}: hand-written only {:?}, SPARQL only {:?}",
                hand.keys()
                    .filter(|o| !sparql.contains_key(*o))
                    .take(3)
                    .collect::<Vec<_>>(),
                sparql
                    .keys()
                    .filter(|o| !hand.contains_key(*o))
                    .take(3)
                    .collect::<Vec<_>>()
            )
        })
        .collect();
    assert!(
        new.is_empty(),
        "differences without a reason:\n{}",
        new.join("\n")
    );
    let stale: Vec<&str> = KNOWN
        .iter()
        .filter(|(rule, only_large, _)| *only_large == large && !differ.contains(rule))
        .map(|(rule, _, _)| *rule)
        .collect();
    assert!(
        stale.is_empty(),
        "known divergences that no longer occur: {stale:?}"
    );
}

/// The conformance sets that are small enough for every run.
const SETS: [&str; 10] = [
    "MicroGrid/MicroGid-BaseCase/MicroGrid-BaseCase-Merged",
    "MicroGrid/MicroGrid-Type1/MicroGrid-Type1-Merged",
    "MicroGrid/MicroGrid-Type2/MicroGrid-Type2-Merged",
    "MiniGrid/MiniGrid-Merged",
    "SmallGrid/SmallGrid-Merged",
    "Svedala/Svedala-Merged",
    "PST/PST_PhaseTapChangerLinear_Type1",
    "PST/PST_PhaseTapChangerLinear_Type2",
    "PST/PST_PhaseTapChangerTable_Type3",
    "PowerFlow/PowerFlow",
];

/// Every constraint in ENTSO-E's files is read and prepared.
#[test]
fn every_constraint_is_prepared() {
    let rules = rules();
    // 220 `sh:sparql` constraints, and 21 that are written as queries.
    assert_eq!(rules.rules.len(), 241);
    assert!(rules.skipped.is_empty(), "{:?}", rules.skipped);
}

/// CGMES 2.4.15 has one, which [`cimvalidation::sparql::cgmes24`] has in Rust: another one would
/// be missing from the built-in rules.
#[test]
fn cgmes_2_4_15_has_one_constraint() {
    let rules = sparql_shapes::from_dirs(&[root().join("CGMES-AP-2.4.15")]).unwrap();
    let ids: BTreeSet<&str> = (rules.rules.iter())
        .map(|r| r.constraint.rule_id.as_str())
        .collect();
    assert_eq!(ids, BTreeSet::from(["cc:ClassCount-property"]));
    let tags: BTreeSet<&str> = (rules.rules.iter())
        .flat_map(|r| r.tags.iter().map(String::as_str))
        .collect();
    assert_eq!(tags, BTreeSet::from(["EQ", "EQ+OP", "EQ+SC"]));
    assert!(rules.skipped.is_empty(), "{:?}", rules.skipped);
}

#[test]
fn the_queries_and_the_hand_written_rules_agree_but_where_known() {
    let rules = rules();
    let mut findings = Findings::new();
    fixtures(&rules, false, false, &mut findings);
    for set in SETS {
        conformance(set, &rules, false, &mut findings);
    }
    node_breaker(&rules, false, &mut findings);
    // Most rules find nothing in this corpus; those that do, agree.
    let agree = findings.len() - differing(&findings).len();
    assert!(agree >= 45, "only {agree} rules agree");
    check(&findings, false);
}

/// With [`cimvalidation::Config::strict`] they agree on everything, also how often.
fn strict_agrees(findings: &Findings) {
    let differ: Vec<String> = findings
        .iter()
        .filter(|(_, (hand, sparql))| hand != sparql)
        .map(|(rule, (hand, sparql))| {
            let of = |a: &Objects, b: &Objects| -> Vec<String> {
                a.iter()
                    .filter(|(o, n)| b.get(*o) != Some(n))
                    .take(3)
                    .map(|(o, n)| format!("{o} ×{n}"))
                    .collect()
            };
            format!(
                "{rule}: hand-written {:?}, SPARQL {:?}",
                of(hand, sparql),
                of(sparql, hand)
            )
        })
        .collect();
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}

/// A model with ConnectivityNodes, by which some queries alone reach the topology. Its
/// second file adds to objects, which gives them a second type.
const NODE_BREAKER: [&str; 2] = [
    r##"<cim:ConnectivityNode rdf:ID="_c1"><cim:ConnectivityNode.TopologicalNode rdf:resource="#_n1"/></cim:ConnectivityNode>
    <cim:ConnectivityNode rdf:ID="_c2"><cim:ConnectivityNode.TopologicalNode rdf:resource="#_n1"/></cim:ConnectivityNode>
    <cim:ConnectivityNode rdf:ID="_c3"><cim:ConnectivityNode.TopologicalNode rdf:resource="#_n3"/></cim:ConnectivityNode>
    <cim:TopologicalNode rdf:ID="_n1"/><cim:TopologicalNode rdf:ID="_n3"/>
    <cim:TopologicalIsland rdf:ID="_i1"><cim:TopologicalIsland.TopologicalNodes rdf:resource="#_n1"/><cim:TopologicalIsland.AngleRefTopologicalNode rdf:resource="#_n1"/></cim:TopologicalIsland>
    <cim:TopologicalIsland rdf:ID="_i3"><cim:TopologicalIsland.TopologicalNodes rdf:resource="#_n3"/></cim:TopologicalIsland>
    <cim:Breaker rdf:ID="_b"><cim:Switch.retained>true</cim:Switch.retained></cim:Breaker>
    <cim:Terminal rdf:ID="_b1"><cim:Terminal.ConductingEquipment rdf:resource="#_b"/><cim:Terminal.ConnectivityNode rdf:resource="#_c1"/><cim:ACDCTerminal.sequenceNumber>1</cim:ACDCTerminal.sequenceNumber></cim:Terminal>
    <cim:Terminal rdf:ID="_b2"><cim:Terminal.ConductingEquipment rdf:resource="#_b"/><cim:Terminal.ConnectivityNode rdf:resource="#_c2"/><cim:ACDCTerminal.sequenceNumber>2</cim:ACDCTerminal.sequenceNumber></cim:Terminal>
    <cim:LinearShuntCompensator rdf:ID="_s"/>
    <cim:Terminal rdf:ID="_s1"><cim:Terminal.ConductingEquipment rdf:resource="#_s"/><cim:Terminal.ConnectivityNode rdf:resource="#_c1"/></cim:Terminal>
    <cim:Terminal rdf:ID="_s2"><cim:Terminal.ConductingEquipment rdf:resource="#_s"/><cim:Terminal.ConnectivityNode rdf:resource="#_c2"/></cim:Terminal>
    <cim:SynchronousMachine rdf:ID="_m"><cim:RotatingMachine.GeneratingUnit rdf:resource="#_u"/><cim:SynchronousMachine.minQ>-10</cim:SynchronousMachine.minQ><cim:SynchronousMachine.maxQ>10</cim:SynchronousMachine.maxQ><cim:SynchronousMachine.referencePriority>1</cim:SynchronousMachine.referencePriority><cim:RegulatingCondEq.RegulatingControl rdf:resource="#_r"/></cim:SynchronousMachine>
    <cim:ThermalGeneratingUnit rdf:ID="_u"><cim:GeneratingUnit.minOperatingP>130</cim:GeneratingUnit.minOperatingP><cim:GeneratingUnit.maxOperatingP>250</cim:GeneratingUnit.maxOperatingP></cim:ThermalGeneratingUnit>
    <cim:Terminal rdf:ID="_m1"><cim:Terminal.ConductingEquipment rdf:resource="#_m"/><cim:Terminal.ConnectivityNode rdf:resource="#_c3"/></cim:Terminal>
    <cim:SynchronousMachine rdf:ID="_k"><cim:RotatingMachine.ratedS>4</cim:RotatingMachine.ratedS><cim:RotatingMachine.GeneratingUnit rdf:resource="#_u"/><cim:SynchronousMachine.InitialReactiveCapabilityCurve rdf:resource="#_q"/></cim:SynchronousMachine>
    <cim:ReactiveCapabilityCurve rdf:ID="_q"/>
    <cim:CurveData rdf:ID="_q1"><cim:CurveData.Curve rdf:resource="#_q"/><cim:CurveData.xvalue>0</cim:CurveData.xvalue><cim:CurveData.y1value>-5</cim:CurveData.y1value><cim:CurveData.y2value>5</cim:CurveData.y2value></cim:CurveData>
    <cim:CurveData rdf:ID="_q2"><cim:CurveData.Curve rdf:resource="#_q"/><cim:CurveData.xvalue>10</cim:CurveData.xvalue><cim:CurveData.y1value>-5</cim:CurveData.y1value><cim:CurveData.y2value>5</cim:CurveData.y2value></cim:CurveData>
    <cim:Terminal rdf:ID="_k1"><cim:Terminal.ConductingEquipment rdf:resource="#_k"/><cim:Terminal.ConnectivityNode rdf:resource="#_c1"/></cim:Terminal>
    <cim:SynchronousMachine rdf:ID="_l"/><cim:Junction rdf:ID="_j"/><cim:VsCapabilityCurve rdf:ID="_v"/>
    <cim:CurveData rdf:ID="_v1"><cim:CurveData.Curve rdf:resource="#_v"/></cim:CurveData>
    <cim:Terminal rdf:ID="_j1"><cim:Terminal.ConductingEquipment rdf:resource="#_j"/><cim:ACDCTerminal.sequenceNumber>2</cim:ACDCTerminal.sequenceNumber></cim:Terminal>
    <cim:OperationalLimitType rdf:ID="_p"><cim:OperationalLimitType.isInfiniteDuration>true</cim:OperationalLimitType.isInfiniteDuration><eu:OperationalLimitType.kind rdf:resource="http://iec.ch/TC57/CIM100-European#LimitKind.patl"/></cim:OperationalLimitType>
    <cim:OperationalLimitSet rdf:ID="_ls"/>
    <cim:CurrentLimit rdf:ID="_p1"><cim:OperationalLimit.OperationalLimitType rdf:resource="#_p"/><cim:OperationalLimit.OperationalLimitSet rdf:resource="#_ls"/></cim:CurrentLimit>
    <cim:CurrentLimit rdf:ID="_p2"><cim:OperationalLimit.OperationalLimitType rdf:resource="#_p"/><cim:OperationalLimit.OperationalLimitSet rdf:resource="#_ls"/></cim:CurrentLimit>
    <cim:RegulatingControl rdf:ID="_r"><cim:RegulatingControl.enabled>true</cim:RegulatingControl.enabled><cim:RegulatingControl.Terminal rdf:resource="#_b1"/></cim:RegulatingControl>"##,
    r##"<cim:Equipment rdf:about="#_s"/><cim:Equipment rdf:about="#_m"/>
    <cim:SvStatus rdf:ID="_ss"><cim:SvStatus.ConductingEquipment rdf:resource="#_s"/><cim:SvStatus.inService>true</cim:SvStatus.inService></cim:SvStatus>
    <cim:SvStatus rdf:ID="_sm"><cim:SvStatus.ConductingEquipment rdf:resource="#_m"/><cim:SvStatus.inService>true</cim:SvStatus.inService></cim:SvStatus>
    <cim:SvPowerFlow rdf:ID="_fm"><cim:SvPowerFlow.Terminal rdf:resource="#_m1"/><cim:SvPowerFlow.p>-125</cim:SvPowerFlow.p><cim:SvPowerFlow.q>20</cim:SvPowerFlow.q></cim:SvPowerFlow>
    <cim:SvPowerFlow rdf:ID="_fk"><cim:SvPowerFlow.Terminal rdf:resource="#_k1"/><cim:SvPowerFlow.p>-50</cim:SvPowerFlow.p><cim:SvPowerFlow.q>20</cim:SvPowerFlow.q></cim:SvPowerFlow>"##,
];

fn node_breaker(rules: &SparqlRules, strict: bool, into: &mut Findings) {
    let set: Vec<CimDataset> = (NODE_BREAKER.iter()).map(|body| cim(body)).collect();
    for solved in [false, true] {
        let profiles = ["EQ", "SSH", "TP", "SV", "OP"].map(String::from).to_vec();
        let mut cfg =
            cimvalidation::combined_config(&set, Some(profiles), Some(solved), true, false, vec![]);
        cfg.strict = strict;
        let hand = cimvalidation::validate_files(set.clone(), &cfg);
        compare(
            &format!("node-breaker solved={solved}"),
            &set,
            &cfg,
            rules,
            hand,
            into,
        );
    }
}

#[test]
fn strict_rules_find_what_the_queries_do() {
    let rules = rules();
    let mut findings = Findings::new();
    fixtures(&rules, true, false, &mut findings);
    fixtures(&rules, true, true, &mut findings);
    for set in SETS {
        conformance(set, &rules, true, &mut findings);
    }
    node_breaker(&rules, true, &mut findings);
    // Rules that read the model in a way of their own do report here.
    for rule in [
        "eq452:CurveData-equationY1",
        "eq452:CurveData-equationY2",
        "eq452:CurveData.xvalue-value",
        "eq600:Substation-count",
        "opn452:Measurement.Terminal-requiredCases",
        "sm456:Model-angleReference",
        "sm6002:RegulatingControl-point",
        "sm6002:RegulatingControl-samePoint",
        "sm600:SvShuntCompensatorSections-SV__4",
        "sm600:SvStatus-SV__4",
        "svs456:SvPowerFlow-instance",
        "svs456:SvPowerFlow.p-synchronousMachine",
        "svs456:SvPowerFlow.q-synchronousMachine",
        "tpn456:Switch-sameTopologicalNode",
    ] {
        assert!(findings.contains_key(rule), "{rule} finds nothing");
    }
    strict_agrees(&findings);
}

#[test]
#[ignore]
fn strict_rules_find_what_the_queries_do_on_large_models() {
    let rules = rules();
    let mut findings = Findings::new();
    for set in ["RealGrid/RealGrid-Merged", "FullGrid/FullGrid-Merged"] {
        conformance(set, &rules, true, &mut findings);
    }
    strict_agrees(&findings);
}

/// RealGrid and FullGrid. Ignored for their size: run with `--release -- --ignored`.
#[test]
#[ignore]
fn the_large_models_agree_but_where_known() {
    let rules = rules();
    let mut findings = Findings::new();
    for set in ["RealGrid/RealGrid-Merged", "FullGrid/FullGrid-Merged"] {
        conformance(set, &rules, false, &mut findings);
    }
    // The differences of the default set show up here too; only those marked large have
    // to.
    let differ = differing(&findings);
    let known: BTreeSet<&str> = KNOWN.iter().map(|(r, _, _)| *r).collect();
    let new: Vec<&&str> = differ.iter().filter(|r| !known.contains(**r)).collect();
    assert!(new.is_empty(), "differences without a reason: {new:?}");
    let missing: Vec<&str> = KNOWN
        .iter()
        .filter(|(rule, large, _)| *large && !differ.contains(rule))
        .map(|(rule, _, _)| *rule)
        .collect();
    assert!(
        missing.is_empty(),
        "known divergences that no longer occur: {missing:?}"
    );
}
