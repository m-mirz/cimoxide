//! ENTSO-E's queries as they are written, for [`Config::strict`].
//!
//! The rules of the other modules check what a constraint's description says. For some the
//! published query does something else: it can never report ([`NEVER`]), or it reads the
//! model differently ([`REPLACED`], [`ON_MACHINE`]). With `strict`, they take the place of ours
//! ([`rewrite`]), so that the findings are those of the queries, also in number: one for each row.
//!
//! `tests/sparql_shapes.rs` holds the two together on the example models and on fixtures. On
//! data that is wrong in many ways at once, a rule not listed here may still count
//! differently from its query.

use std::collections::{BTreeMap, BTreeSet};

use cimmodel::base::{FastMap as HashMap, FastSet as HashSet};
use cimmodel::{CimDataset, Element};

use super::Fields;
use crate::{Config, Violation};

/// Rules that can never report, whatever the data. Why is in the test's `KNOWN`, but for
/// `All-HGEN2`: its shape has no target, as the two it names are in an `sh:or`.
const NEVER: [&str; 18] = [
    "all600:All-GENC1",
    "all600:All-GENC5",
    "all600:All-HGEN2",
    "all600:Float-specialValues",
    "eq600:ReactiveCapabilityCurve-units",
    "eq452:VsCapabilityCurve-VsCapabilityCurveCount",
    "equ:ACDCTerminal.sequenceNumber-numbering",
    "equ:OperationalLimitType.isInfiniteDuration-usage",
    "equ:Terminal.phases-consistencyConnectivityNode",
    "sm600:SvTapStep.position-SV__4",
    "sshn301:TapChanger.step-valueType",
    "sshn456:ShuntCompensator.sections-value",
    "sshn456:TapChanger.step-value",
    "svs456:SvShuntCompensatorSections.sections-value",
    "svs456:SvTapStep.position-value",
    "svs456:SvVoltage.v-absoluteLimit",
    "svs456:SvVoltage.v-limits",
    "tpn301:Terminal.phases-consistencyTopologicalNode",
];

/// A rule this module has a version of, with its fixed text.
struct Rule {
    id: &'static str,
    name: &'static str,
    property: &'static str,
    message: &'static str,
    severity: &'static str,
}

const SUBSTATION_COUNT: Rule = Rule {
    id: "eq600:Substation-count",
    name: "C:600:EQ:Substation:count",
    property: "rdf:type",
    message: "The model has one Substation, or as many as VoltageLevels.",
    severity: "sh:Warning",
};
const MEASUREMENT: Rule = Rule {
    id: "opn452:Measurement.Terminal-requiredCases",
    name: "C:452:OP:Measurement.Terminal:requiredCases",
    property: "Measurement.PowerSystemResource",
    message: "Measurement.Terminal is not a terminal of the equipment, or is present for TapPosition or SwitchPosition, or is missing for another type.",
    severity: "sh:Violation",
};
const SAME_NODE: Rule = Rule {
    id: "tpn456:Switch-sameTopologicalNode",
    name: "C:456:TP:Terminal:switch",
    property: "Switch.retained",
    message: "Terminal-s of retained Switch (or its subclasses) connect same TopologicalNode.",
    severity: "sh:Violation",
};
const ANGLE_REFERENCE: Rule = Rule {
    id: "sm456:Model-angleReference",
    name: "C:456:SSH:NA:angleReference",
    property: "SynchronousMachine.referencePriority",
    message: "The model does not have one SynchronousMachine with referencePriority 1 in the TopologicalIsland of an angle reference.",
    severity: "sh:Violation",
};
const SV_STATUS: Rule = Rule {
    id: "sm600:SvStatus-SV__4",
    name: "C:600:SV:SvStatus:SV__4",
    property: "rdf:type",
    message: "SvStatus is not instantiated for a ConductingEquipment connected to a TopologicalNode which is referenced by a TopologicalIsland.",
    severity: "sh:Violation",
};
const SV_SECTIONS: Rule = Rule {
    id: "sm600:SvShuntCompensatorSections-SV__4",
    name: "C:600:SV:SvShuntCompensatorSections:SV__4",
    property: "rdf:type",
    message: "SvShuntCompensatorSections is not instantiated for a ShuntCompensator connected to a TopologicalNode which is referenced by a TopologicalIsland.",
    severity: "sh:Violation",
};
const SV_POWER_FLOW: Rule = Rule {
    id: "svs456:SvPowerFlow-instance",
    name: "R:456:SV:SvPowerFlow:instance",
    property: "rdf:type",
    message: "SvPowerFlow is not instantiated for the required instances of energized equipment.",
    severity: "sh:Violation",
};
const CONTROL_POINT: Rule = Rule {
    id: "sm6002:RegulatingControl-point",
    name: "C:600:EQ:RegulatingControl:point",
    property: "rdf:type",
    message: "The controlled point and the controlling equipment are not located in the same TopologicalIsland.",
    severity: "sh:Violation",
};
const SAME_POINT: Rule = Rule {
    id: "sm6002:RegulatingControl-samePoint",
    name: "C:452:EQ:RegulatingControl:samePoint",
    property: "rdf:type",
    message: "Enabled RegulatingControl-s of the same type associated with the same TopologicalNode have different target values.",
    severity: "sh:Violation",
};

const COUPLING: Rule = Rule {
    id: "scn301:MutualCoupling-terminalsAssignment",
    name: "C:301:SC:MutualCoupling:terminalsAssignment",
    property: "MutualCoupling.First_Terminal",
    message: "The terminals are either not related to ACLineSegment or the first and the second terminal associations are not pointing to different ACLineSegments.",
    severity: "sh:Violation",
};
const INTERCHANGE: Rule = Rule {
    id: "sshn301:ControlArea-netInterchangeCalculation",
    name: "C:301:SSH:ControlArea:netInterchangeCalculation",
    property: "ControlArea.netInterchange",
    message: "The sum of the EquivalentInjections which are connected to the BoundaryPoint-s differs from the ControlArea.netInterchange.",
    severity: "sh:Warning",
};
const TERMINAL_NODE: Rule = Rule {
    id: "tpn600:Terminal-EXCH8TopologicalNode",
    name: "C:600:EQ:Terminal:EXCH8TopologicalNode",
    property: "rdf:type",
    message: "The Terminal is referenced by a RegulatingControl but is not associated with a TopologicalNode.",
    severity: "sh:Violation",
};
const SWITCH_LEVELS: Rule = Rule {
    id: "eq452:Switch-connection",
    name: "C:452:EQ:Switch:connection",
    property: "rdf:type",
    message: "Switch (or its subclasses) connects ConnectivityNode-s that are not contained in either the same VoltageLevel or in different VoltageLevel-s which have the same BaseVoltage.",
    severity: "sh:Violation",
};
const ONE_NODE: Rule = Rule {
    id: "eq452:Terminal-connection",
    name: "C:452:EQ:Terminal:connection",
    property: "rdf:type",
    message: "Terminal-s of a two-terminal ConductingEquipment (or any of its subclasses) connect to the same ConnectivityNode.",
    severity: "sh:Violation",
};
const PHASES: Rule = Rule {
    id: "equ:Terminal.phases-consistencyEquipment",
    name: "C:301:EQ:Terminal.phases:consistencyEquipment",
    property: "Terminal.phases",
    message: "The phase codes for terminals of 2-terminal equipment are not consistent.",
    severity: "sh:Violation",
};
const PATL: Rule = Rule {
    id: "equ:LimitKind.patl-numberOfLimitType",
    name: "C:301:EQ:LimitKind.patl:numberOfLimitType",
    property: "rdf:type",
    message: "OperationalLimitType.isInfiniteDuration is not set to true for the PATL type.",
    severity: "sh:Violation",
};
const TC: Rule = Rule {
    id: "equ:LimitKind.tc-duration",
    name: "C:301:EQ:LimitKind.tc:duration",
    property: "rdf:type",
    message: "OperationalLimitType.acceptableDuration of the TC type is not 0.",
    severity: "sh:Violation",
};
const EXPONENTS: Rule = Rule {
    id: "equ:LoadResponseCharacteristic.exponentModel-exponentCoefficient",
    name: "C:301:EQ:LoadResponseCharacteristic.exponentModel:exponent|C:301:EQ:LoadResponseCharacteristic.exponentModel:coefficient|C:301:EQ:LoadResponseCharacteristic.exponentModel:coefficientSum",
    property: "LoadResponseCharacteristic.exponentModel",
    message: "Required attributes of the model are missing, or those of both are mixed, or the coefficients of active or of reactive power do not add up to 1.",
    severity: "sh:Violation",
};
const NEUTRAL_U: Rule = Rule {
    id: "eq600:TapChanger.neutralU-valueRangePair",
    name: "C:600:EQ:TapChanger.neutralU:ValueRangePair",
    property: "TapChanger.neutralU",
    message: "The value is not the same as the PowerTransformerEnd.ratedU.",
    severity: "sh:Violation",
};
const CURVE_Y1: Rule = Rule {
    id: "eq452:CurveData-equationY1",
    name: "C:452:EQ:CurveData.Curve:equationY1",
    property: "CurveData.y1value",
    message: "CurveData.xvalue^2+CurveData.y1value^2 is greater than RotatingMachine.ratedS^2.",
    severity: "sh:Violation",
};
const CURVE_Y2: Rule = Rule {
    id: "eq452:CurveData-equationY2",
    name: "C:452:EQ:CurveData.Curve:equationY2",
    property: "CurveData.y2value",
    message: "CurveData.xvalue^2+CurveData.y2value^2 is greater than RotatingMachine.ratedS^2.",
    severity: "sh:Violation",
};
const CURVE_X: Rule = Rule {
    id: "eq452:CurveData.xvalue-value",
    name: "C:452:EQ:CurveData.xvalue:value",
    property: "GeneratingUnit.minOperatingP",
    message: "The CurveData.xvalue for ReactiveCapabilityCurve are not consistent with GeneratingUnit.minOperatingP and GeneratingUnit.maxOperatingP.",
    severity: "sh:Violation",
};
const TIE_FLOW: Rule = Rule {
    id: "eqbdn301:BoundaryPoint.isExcludedFromAreaInterchange-requiredTieFlow",
    name: "C:301:EQBD:BoundaryPoint.isExcludedFromAreaInterchange:requiredTieFlow",
    property: "BoundaryPoint.isExcludedFromAreaInterchange",
    message: "There is either TieFlow modelled in case the value is true or there are no TieFlow modelled in case the value is false.",
    severity: "sh:Violation",
};
const TARGET_VALUE: Rule = Rule {
    id: "eqn452:RegulatingControl.targetValue-tapChanger",
    name: "C:452:EQ:RegulatingControl.targetValue:tapChanger",
    property: "RegulatingControl.targetValue",
    message: "The RegulatingControl.targetValue is outside the TapChanger capability.",
    severity: "sh:Violation",
};
const SECTIONS: Rule = Rule {
    id: "sm600:SvShuntCompensatorSections.sections-SV__4",
    name: "C:600:SV:SvShuntCompensatorSections.sections:SV__4",
    property: "ShuntCompensator.sections",
    message: "SvShuntCompensatorSections.sections is not the same as ShuntCompensator.sections for non-regulating ShuntCompensator.",
    severity: "sh:Violation",
};
const SV_VOLTAGE: Rule = Rule {
    id: "sm600:SvVoltage-SV__4",
    name: "C:600:SV:SvVoltage:SV__4",
    property: "rdf:type",
    message: "SvVoltage is not instantiated for a TopologicalNode which is referenced by a TopologicalIsland.",
    severity: "sh:Violation",
};
const REGIONS: Rule = Rule {
    id: "eq600:GeographicalRegion-EQ__4",
    name: "C:600:EQ:GeographicalRegion:EQ__4",
    property: "rdf:type",
    message: "Muliple GeographicalRegion-s are present.",
    severity: "sh:Violation",
};

const ISLANDS: Rule = Rule {
    id: "sv456:TopologicalIsland-instance",
    name: "C:456:SV:TopologicalIsland:instance",
    property: "rdf:type",
    message: "No TopologicalIsland instantiated.",
    severity: "sh:Violation",
};

const REPLACED: [&Rule; 28] = [
    &REGIONS,
    &ISLANDS,
    &SWITCH_LEVELS,
    &ONE_NODE,
    &PHASES,
    &PATL,
    &TC,
    &EXPONENTS,
    &NEUTRAL_U,
    &CURVE_Y1,
    &CURVE_Y2,
    &CURVE_X,
    &TIE_FLOW,
    &TARGET_VALUE,
    &SECTIONS,
    &SV_VOLTAGE,
    &COUPLING,
    &INTERCHANGE,
    &TERMINAL_NODE,
    &SUBSTATION_COUNT,
    &MEASUREMENT,
    &SAME_NODE,
    &ANGLE_REFERENCE,
    &SV_STATUS,
    &SV_SECTIONS,
    &SV_POWER_FLOW,
    &CONTROL_POINT,
    &SAME_POINT,
];

/// The shape table has this one too.
const IN_TABLE: &str = "all600:Model.modelingAuthoritySet-marp10-12";

/// In a file of unsolved models' rules, which ours run in either state.
const UNSOLVED_ONLY: &str = "dyn457:TurbineGovernorDynamics-mbaseEquation";

/// Joins the points of the machine's curve also in its case of a machine without one.
const CURVE_ONLY: &str = "eq452:SynchronousMachine-reactiveLimits";

/// Leave out the findings of our rules that the queries do not have. [`rewrite`] adds
/// those only the queries have.
pub(crate) fn drop_ours(ds: &CimDataset, cfg: &Config, found: &mut Vec<Violation>) {
    let has_curve = |machine: &str| {
        let curve = "SynchronousMachine.InitialReactiveCapabilityCurve";
        (ds.entries.get(machine)).is_some_and(|m| Fields::of(m).has(curve))
    };
    found.retain(|v| {
        let id = v.rule_id.as_str();
        !NEVER.contains(&id)
            && id != IN_TABLE
            && !id.starts_with("prof10:")
            && !REPLACED.iter().any(|r| r.id == id)
            && (cfg.not_solved || id != UNSOLVED_ONLY)
            && (id != CURVE_ONLY || has_curve(&v.object_id))
    });
}

/// The rules whose query reports the machine where ours reports its flow. The one on p asks
/// for the unit's limits also where a curve takes their place.
const ON_MACHINE: [&str; 2] = [
    "svs456:SvPowerFlow.p-synchronousMachine",
    "svs456:SvPowerFlow.q-synchronousMachine",
];

fn on_machine(g: &Graph, found: &mut Vec<Violation>) {
    found.retain_mut(|v| {
        if !ON_MACHINE.contains(&v.rule_id.as_str()) {
            return true;
        }
        let Some(machine) = (g.to(&v.object_id, "SvPowerFlow.Terminal").first())
            .and_then(|t| g.to(t, "Terminal.ConductingEquipment").first())
        else {
            return false;
        };
        v.object_id = machine.clone();
        v.class = "SynchronousMachine".into();
        let limits = || {
            (g.to(machine, "RotatingMachine.GeneratingUnit").first())
                .and_then(|unit| g.of(unit))
                .is_some_and(|unit| {
                    unit.has("GeneratingUnit.minOperatingP")
                        && unit.has("GeneratingUnit.maxOperatingP")
                })
        };
        v.rule_id == ON_MACHINE[1] || limits()
    });
}

/// The rules whose query gives a row for each class of the object found, of which an object
/// that several files describe may have more than one.
const PER_TYPE: [&str; 2] = ["all600:All-GENC4", UNSOLVED_ONLY];

fn per_type(ds: &CimDataset, found: &mut Vec<Violation>) {
    let mut more = Vec::new();
    for v in found.iter() {
        if PER_TYPE.contains(&v.rule_id.as_str())
            && let Some(e) = ds.entries.get(&v.object_id)
        {
            more.extend(e.types().skip(1).map(|_| v.clone()));
        }
    }
    found.append(&mut more);
}

/// Put the queries of [`REPLACED`] in the place of our rules on the merged dataset, each
/// when its file applies.
pub(crate) fn rewrite(ds: &CimDataset, cfg: &Config, found: &mut Vec<Violation>) {
    drop_ours(ds, cfg, found);
    let g = Graph::new(ds);
    on_machine(&g, found);
    per_type(ds, found);
    let out = found;
    prof10(&g, out);
    if cfg.covers("EQ") {
        substation_count(&g, out);
        let regions = ds.by_type.get("GeographicalRegion").map_or(0, Vec::len);
        g.report(&REGIONS, None, usize::from(regions > 1), out);
        two_terminals(&g, out);
        limit_kinds(&g, out);
        load_response(&g, out);
        neutral_voltage(&g, out);
        curves(&g, out);
    }
    if cfg.not_solved && cfg.covers("EQ") {
        target_value(&g, out);
    }
    if cfg.not_solved && cfg.covers("EQBD") {
        tie_flow(&g, out);
    }
    if cfg.solved && cfg.common {
        sections(&g, out);
        sv_voltage(&g, out);
    }
    if cfg.not_solved && cfg.covers("OP") {
        measurement_terminal(&g, out);
    }
    if cfg.not_solved && cfg.covers("TP") {
        same_topological_node(&g, out);
        terminal_node(&g, out);
    }
    if cfg.not_solved && cfg.covers("SC") {
        mutual_coupling(&g, out);
    }
    if cfg.not_solved && cfg.covers("SSH") {
        net_interchange(&g, out);
    }
    if cfg.covers("SV") {
        let islands = ds.by_type.get("TopologicalIsland").map_or(0, Vec::len);
        g.report(&ISLANDS, None, usize::from(islands == 0), out);
    }
    if cfg.solved && cfg.covers("SV") {
        sv_power_flow(&g, out);
    }
    if cfg.common && cfg.solved {
        out.extend(super::common_solved_mas::dangling_from_nc(ds));
        angle_reference(&g, out);
        sv_status(&g, out);
        sv_sections(&g, out);
        control_point(&g, out);
        same_point(&g, out);
    }
}

/// What a header's dependencies have to be, by the profile of the file.
enum Depends {
    /// On a file of this profile.
    On(&'static str),
    /// On files of these profiles only, a finding for each other one, and of no more than
    /// this many.
    Only(usize, &'static [&'static str]),
    /// On this many files, and on one of this profile.
    CountOn(usize, usize, &'static str),
    /// On one file, of one of these profiles.
    OneOf(&'static [&'static str]),
}

const EQ: &str = "CoreEquipment-EU/3.0";
const EQBD: &str = "EquipmentBoundary-EU/3.0";
const SC: &str = "ShortCircuit-EU/3.0";
const OP: &str = "Operation-EU/3.0";
const DY: &str = "Dynamics-EU/1.0";
const TP: &str = "Topology-EU/3.0";
const SSH: &str = "SteadyStateHypothesis-EU/3.0";
const DL: &str = "DiagramLayout-EU/3.0";
const GL: &str = "GeographicalLocation-EU/3.0";
const SV: &str = "StateVariables-EU/3.0";

/// The PROF10 shapes: the class and the profile of the header they are for, which our rules
/// do not tell apart, and what they ask of it.
#[rustfmt::skip]
const PROF10: [(&str, &str, &str, Depends); 14] = [
    ("PROF10-EQ", "FullModel", EQ, Depends::On(EQBD)),
    ("PROF10-EQ", "DifferenceModel", EQ, Depends::On(EQBD)),
    ("PROF10-DL", "FullModel", DL, Depends::Only(usize::MAX, &[DY, TP, EQ, SC, OP])),
    ("PROF10-GL", "FullModel", GL, Depends::Only(2, &[EQBD, EQ, SC, OP])),
    ("PROF10-GL", "DifferenceModel", GL, Depends::Only(2, &[EQBD, EQ, SC, OP])),
    ("PROF10-DY", "FullModel", DY, Depends::CountOn(1, 1, EQ)),
    ("DiffModel-DY", "DifferenceModel", DY, Depends::CountOn(1, 1, EQ)),
    ("PROF10-SSH", "FullModel", SSH, Depends::CountOn(1, 1, EQ)),
    ("PROF10-SV", "FullModel", SV, Depends::CountOn(1, 1, TP)),
    ("PROF10-TP", "FullModel", TP, Depends::CountOn(1, usize::MAX, SSH)),
    ("PROF10-SC", "FullModel", SC, Depends::OneOf(&[EQ, EQBD, OP])),
    ("DiffModel-SC", "DifferenceModel", SC, Depends::OneOf(&[EQ, EQBD, OP, SC])),
    ("PROF10-OP", "FullModel", OP, Depends::OneOf(&[EQ, EQBD, SC])),
    ("DiffModel-OP", "DifferenceModel", OP, Depends::OneOf(&[EQ, EQBD, OP, SC])),
];

fn prof10(g: &Graph, out: &mut Vec<Violation>) {
    let profiles = |model: &str| -> Vec<&str> {
        let texts = g.of(model).map(|m| m.texts("Model.profile"));
        (texts.into_iter().flatten())
            .map(|p| p.trim_start_matches("http://iec.ch/TC57/ns/CIM/"))
            .collect()
    };
    for (model, e) in g.instances(&["FullModel", "DifferenceModel"]) {
        let own = profiles(model);
        let on: BTreeSet<&String> =
            (Fields::of(e).references("Model.DependentOn").iter()).collect();
        let of: BTreeSet<&str> = on.iter().flat_map(|d| profiles(d)).collect();
        for (rule, class, profile, depends) in &PROF10 {
            if !own.contains(profile) || !g.is_a(model, class) {
                continue;
            }
            let others = |allowed: &[&str]| of.iter().filter(|p| !allowed.contains(p)).count();
            let findings = match depends {
                Depends::On(p) => usize::from(!of.contains(p)),
                Depends::Only(most, allowed) => others(allowed) + usize::from(of.len() > *most),
                Depends::CountOn(least, most, p) => {
                    usize::from(on.len() < *least || on.len() > *most || !of.contains(p))
                }
                Depends::OneOf(allowed) => usize::from(on.len() != 1 || others(allowed) > 0),
            };
            let severity = match *rule {
                "PROF10-EQ" => "sh:Info",
                _ => "sh:Violation",
            };
            out.extend(std::iter::repeat_n(
                Violation {
                    object_id: model.to_string(),
                    rule_id: format!("prof10:{rule}"),
                    class: e.type_name().into(),
                    property: "Model.profile".into(),
                    message: "The file header dependencies cardinalities and types are not according to PROF10.".into(),
                    severity: severity.into(),
                    name: "C:600:ALL:NA:PROF10".into(),
                    description: String::new(),
                },
                findings,
            ));
        }
    }
}

/// The model read along references, in both directions. A step gives a node as often as the
/// path reaches it, as a SPARQL path does.
struct Graph<'a> {
    ds: &'a CimDataset,
    /// Field → referenced mRID → who refers to it.
    inverse: HashMap<&'static str, HashMap<&'a str, Vec<&'a str>>>,
}

/// The references followed backwards.
const INVERSE: [&str; 19] = [
    "BoundaryPoint.ConnectivityNode",
    "CurveData.Curve",
    "OperationalLimit.OperationalLimitType",
    "SvVoltage.TopologicalNode",
    "SynchronousMachine.InitialReactiveCapabilityCurve",
    "TieFlow.Terminal",
    "VoltageLevel.Substation",
    "ConnectivityNode.TopologicalNode",
    "RegulatingCondEq.RegulatingControl",
    "RegulatingControl.Terminal",
    "SvPowerFlow.Terminal",
    "SvShuntCompensatorSections.ShuntCompensator",
    "SvStatus.ConductingEquipment",
    "TapChanger.TapChangerControl",
    "Terminal.ConductingEquipment",
    "Terminal.ConnectivityNode",
    "Terminal.TopologicalNode",
    "TieFlow.ControlArea",
    "TopologicalIsland.TopologicalNodes",
];

impl<'a> Graph<'a> {
    fn new(ds: &'a CimDataset) -> Self {
        let mut inverse: HashMap<&'static str, HashMap<&'a str, Vec<&'a str>>> =
            INVERSE.iter().map(|f| (*f, HashMap::default())).collect();
        for (mrid, e) in &ds.entries {
            for field in INVERSE {
                for target in Fields::of(e).references(field) {
                    let of_field = inverse.get_mut(field).expect("seeded above");
                    let from = of_field.entry(target).or_default();
                    // A list may name its target twice, which is one triple.
                    if from.last() != Some(&mrid.as_str()) {
                        from.push(mrid);
                    }
                }
            }
        }
        Self { ds, inverse }
    }

    fn of(&self, mrid: &str) -> Option<Fields<'a>> {
        self.ds.entries.get(mrid).map(Fields::of)
    }

    /// `mrid field ?x`.
    fn to(&self, mrid: &str, field: &str) -> &'a [String] {
        self.of(mrid).map_or(&[], |f| f.references(field))
    }

    /// `?x field mrid`.
    fn from(&self, mrid: &str, field: &'static str) -> &[&'a str] {
        self.inverse[field].get(mrid).map_or(&[], Vec::as_slice)
    }

    /// The objects of these classes, sorted by mRID.
    fn instances(&self, classes: &[&str]) -> Vec<(&'a str, &'a Element)> {
        let mut all: Vec<(&str, &Element)> = (classes.iter())
            .flat_map(|c| self.ds.by_type.get(*c).into_iter().flatten())
            .map(|m| (m.as_str(), &self.ds.entries[m]))
            .collect();
        all.sort_unstable_by_key(|(m, _)| *m);
        all
    }

    /// A terminal's TopologicalNodes, through its ConnectivityNode alone.
    fn nodes(&self, terminal: &str) -> Vec<&'a str> {
        (self.to(terminal, "Terminal.ConnectivityNode").iter())
            .flat_map(|cn| self.to(cn, "ConnectivityNode.TopologicalNode"))
            .map(String::as_str)
            .collect()
    }

    /// The TopologicalIslands of a terminal's [`Self::nodes`].
    fn islands(&self, terminal: &str) -> Vec<&'a str> {
        (self.nodes(terminal).iter())
            .flat_map(|tn| self.from(tn, "TopologicalIsland.TopologicalNodes"))
            .copied()
            .collect()
    }

    fn equipment_islands(&self, equipment: &str) -> Vec<&'a str> {
        (self.from(equipment, "Terminal.ConductingEquipment").iter())
            .flat_map(|t| self.islands(t))
            .collect()
    }

    /// `equipment ^SvStatus.ConductingEquipment/SvStatus.inService true`: how often.
    fn in_service(&self, equipment: &str) -> usize {
        (self.from(equipment, "SvStatus.ConductingEquipment").iter())
            .filter(|s| self.is(s, "SvStatus.inService", true))
            .count()
    }

    fn is_a(&self, mrid: &str, class: &str) -> bool {
        (self.ds.entries.get(mrid)).is_some_and(|e| e.types().any(|t| t.qualified == class))
    }

    fn is(&self, mrid: &str, field: &str, value: bool) -> bool {
        self.of(mrid).and_then(|f| f.bool(field)) == Some(value)
    }

    /// Report `rule` on `mrid`, or on the model as a whole.
    fn report(&self, rule: &Rule, mrid: Option<&str>, times: usize, out: &mut Vec<Violation>) {
        let class = mrid
            .and_then(|m| self.ds.entries.get(m))
            .map_or("", |e| e.type_name());
        for _ in 0..times {
            out.push(Violation {
                object_id: mrid.unwrap_or("global").to_string(),
                rule_id: rule.id.into(),
                class: class.to_string(),
                property: rule.property.into(),
                message: rule.message.into(),
                severity: rule.severity.into(),
                name: rule.name.into(),
                description: String::new(),
            });
        }
    }
}

/// Counts over the whole model. Without either class there is no row to filter.
fn substation_count(g: &Graph, out: &mut Vec<Violation>) {
    let count = |class: &str| g.ds.by_type.get(class).map_or(0, Vec::len);
    let (substations, levels) = (count("Substation"), count("VoltageLevel"));
    if substations > 0 && levels > 0 && (substations == 1 || substations == levels) {
        g.report(&SUBSTATION_COUNT, None, 1, out);
    }
}

const SWITCHES: [&str; 9] = [
    "Switch",
    "Cut",
    "Disconnector",
    "Fuse",
    "GroundDisconnector",
    "Jumper",
    "Breaker",
    "LoadBreakSwitch",
    "DisconnectingCircuitBreaker",
];
const OTHER_TWO_TERMINAL: [&str; 9] = [
    "ACLineSegment",
    "DCLineSegment",
    "DCSeriesDevice",
    "DCSwitch",
    "DCDisconnector",
    "DCBreaker",
    "DCChopper",
    "SeriesCompensator",
    "EquivalentBranch",
];

/// The checks of a terminal numbered 1 against one numbered 2: a row for each such pair.
fn two_terminals(g: &Graph, out: &mut Vec<Violation>) {
    let pairs = |mrid: &str| -> Vec<(&str, &str)> {
        let terminals = g.from(mrid, "Terminal.ConductingEquipment");
        let numbered = |n: i64| terminals.iter().filter(move |t| sequence(g, t) == Some(n));
        numbered(1)
            .flat_map(|a| numbered(2).map(move |b| (*a, *b)))
            .collect()
    };
    for (mrid, _) in g.instances(&[&SWITCHES[..], &OTHER_TWO_TERMINAL[..]].concat()) {
        let pairs = pairs(mrid);
        let same = (pairs.iter())
            .flat_map(|(a, b)| {
                let second = g.to(b, "Terminal.ConnectivityNode");
                (g.to(a, "Terminal.ConnectivityNode").iter())
                    .map(|cn| second.iter().filter(|other| *other == cn).count())
            })
            .sum();
        g.report(&ONE_NODE, Some(mrid), same, out);
        let code = |t: &str| g.of(t).and_then(|t| t.enumeration("Terminal.phases"));
        let differ = (pairs.iter())
            .filter(|(a, b)| a != b && phases_differ(code(a), code(b)))
            .count();
        g.report(&PHASES, Some(mrid), differ, out);
    }
    for (mrid, _) in g.instances(&SWITCHES) {
        let mut rows = 0;
        for (a, b) in pairs(mrid) {
            let (a, b) = (container_voltages(g, a), container_voltages(g, b));
            rows += (a.iter())
                .map(|x| b.iter().filter(|y| *y != x).count())
                .sum::<usize>();
        }
        g.report(&SWITCH_LEVELS, Some(mrid), rows, out);
    }
}

/// A missing code on the second terminal counts only against one with a neutral.
fn phases_differ(first: Option<&str>, second: Option<&str>) -> bool {
    let neutral = |p: &str| ["PhaseCode.ABCN", "PhaseCode.N"].contains(&p);
    match (first, second) {
        (Some(a), Some(b)) => {
            (neutral(a) && !neutral(b)) || (a == "PhaseCode.ABC" && b != "PhaseCode.ABC")
        }
        (Some(a), None) => neutral(a),
        (None, _) => false,
    }
}

/// The nominal voltages of the levels a terminal's ConnectivityNode is in: one for each way
/// there from its container, which is a Bay, a VoltageLevel, a Substation or a
/// DCConverterUnit.
fn container_voltages(g: &Graph, terminal: &str) -> Vec<f64> {
    let mut out = Vec::new();
    for cn in g.to(terminal, "Terminal.ConnectivityNode") {
        for container in g.to(cn, "ConnectivityNode.ConnectivityNodeContainer") {
            let mut levels: Vec<&str> = vec![container];
            levels.extend(g.to(container, "Bay.VoltageLevel").iter().map(|l| &**l));
            levels.extend(g.from(container, "VoltageLevel.Substation"));
            for substation in g.to(container, "DCConverterUnit.Substation") {
                levels.extend(g.from(substation, "VoltageLevel.Substation"));
            }
            out.extend(levels.iter().flat_map(|l| nominal_voltages(g, l)));
        }
    }
    out
}

fn nominal_voltages(g: &Graph, level: &str) -> Vec<f64> {
    (g.to(level, "VoltageLevel.BaseVoltage").iter())
        .filter_map(|bv| g.of(bv)?.f64("BaseVoltage.nominalVoltage"))
        .collect()
}

/// A group for each OperationalLimitSet with limits of the type. How many limits a group has
/// is not tested: the HAVING names the count as only the SELECT does, where it is unbound.
fn limit_kinds(g: &Graph, out: &mut Vec<Violation>) {
    for (mrid, e) in g.instances(&["OperationalLimitType"]) {
        let limit_type = Fields::of(e);
        let limits = g.from(mrid, "OperationalLimit.OperationalLimitType");
        let sets = |counts: &dyn Fn(&str) -> bool| -> usize {
            (limits.iter())
                .filter(|l| counts(l))
                .flat_map(|l| g.to(l, "OperationalLimit.OperationalLimitSet"))
                .collect::<BTreeSet<_>>()
                .len()
        };
        match limit_type.enumeration("OperationalLimitType.kind") {
            Some("LimitKind.patl") => {
                if limit_type.bool("OperationalLimitType.isInfiniteDuration") == Some(false) {
                    let classes = ["ApparentPowerLimit", "ActivePowerLimit", "CurrentLimit"];
                    let rows = sets(&|l| classes.iter().any(|c| g.is_a(l, c)));
                    g.report(&PATL, Some(mrid), rows, out);
                }
            }
            Some("LimitKind.tc") => {
                let duration = limit_type.f64("OperationalLimitType.acceptableDuration");
                if duration.is_some_and(|d| d != 0.0) {
                    g.report(&TC, Some(mrid), sets(&|_| true), out);
                }
            }
            _ => {}
        }
    }
}

/// Compares the sums with 1 exactly.
fn load_response(g: &Graph, out: &mut Vec<Violation>) {
    for (mrid, e) in g.instances(&["LoadResponseCharacteristic"]) {
        let of = |name: &str| Fields::of(e).f64(&format!("LoadResponseCharacteristic.{name}"));
        let exponents = [
            "pFrequencyExponent",
            "pVoltageExponent",
            "qFrequencyExponent",
            "qVoltageExponent",
        ]
        .map(of);
        let p = ["pConstantCurrent", "pConstantImpedance", "pConstantPower"].map(of);
        let q = ["qConstantCurrent", "qConstantImpedance", "qConstantPower"].map(of);
        let coefficients = [p, q].concat();
        let sum = |of: [Option<f64>; 3]| of.iter().flatten().fold(0.0, |a, b| a + b);
        let fails = match Fields::of(e).bool("LoadResponseCharacteristic.exponentModel") {
            Some(true) => {
                exponents.iter().any(Option::is_none) || coefficients.iter().any(Option::is_some)
            }
            Some(false) => {
                exponents.iter().any(Option::is_some)
                    || coefficients.iter().any(Option::is_none)
                    || sum(p) != 1.0
                    || sum(q) != 1.0
            }
            None => false,
        };
        g.report(&EXPONENTS, Some(mrid), usize::from(fails), out);
    }
}

/// Compares the voltages exactly.
fn neutral_voltage(g: &Graph, out: &mut Vec<Violation>) {
    let classes = [
        "RatioTapChanger",
        "PhaseTapChangerTabular",
        "PhaseTapChangerSymmetrical",
        "PhaseTapChangerAsymmetrical",
        "PhaseTapChangerLinear",
    ];
    for (mrid, e) in g.instances(&classes) {
        let Some(neutral) = Fields::of(e).f64("TapChanger.neutralU") else {
            continue;
        };
        let ends = ["RatioTapChanger", "PhaseTapChanger"].map(|class| {
            (g.to(mrid, &format!("{class}.TransformerEnd")).first())
                .and_then(|end| g.of(end)?.f64("PowerTransformerEnd.ratedU"))
        });
        let fails = ends.iter().flatten().any(|rated| *rated != neutral);
        g.report(&NEUTRAL_U, Some(mrid), usize::from(fails), out);
    }
}

/// The points of reactive capability curves against each machine with the curve, compared
/// exactly.
fn curves(g: &Graph, out: &mut Vec<Violation>) {
    const CURVE: &str = "SynchronousMachine.InitialReactiveCapabilityCurve";
    for (mrid, e) in g.instances(&["CurveData"]) {
        let point = Fields::of(e);
        let Some(x) = point.f64("CurveData.xvalue") else {
            continue;
        };
        for curve in point.references("CurveData.Curve") {
            if !g.is_a(curve, "ReactiveCapabilityCurve") {
                continue;
            }
            for (rule, y) in [
                (&CURVE_Y1, point.f64("CurveData.y1value")),
                (&CURVE_Y2, point.f64("CurveData.y2value")),
            ] {
                let Some(y) = y else { continue };
                let rows = (g.from(curve, CURVE).iter())
                    .filter_map(|m| g.of(m)?.f64("RotatingMachine.ratedS"))
                    .filter(|s| x * x + y * y > s * s)
                    .count();
                g.report(rule, Some(mrid), rows, out);
            }
        }
    }
    for (mrid, e) in g.instances(&["SynchronousMachine"]) {
        let xs: Vec<f64> = (g.to(mrid, CURVE).iter())
            .flat_map(|c| g.from(c, "CurveData.Curve"))
            .filter_map(|p| g.of(p)?.f64("CurveData.xvalue"))
            .collect();
        let unit = Fields::of(e).reference("RotatingMachine.GeneratingUnit");
        let limit = |name: &str| g.of(unit?)?.f64(name);
        if let (false, Some(min), Some(max)) = (
            xs.is_empty(),
            limit("GeneratingUnit.minOperatingP"),
            limit("GeneratingUnit.maxOperatingP"),
        ) {
            let fits = xs.iter().copied().fold(f64::INFINITY, f64::min) == min
                && xs.iter().copied().fold(f64::NEG_INFINITY, f64::max) == max;
            g.report(&CURVE_X, Some(mrid), usize::from(!fits), out);
        }
    }
}

/// A row for each choice of a tap changer for each of the values read.
fn target_value(g: &Graph, out: &mut Vec<Violation>) {
    for (mrid, e) in g.instances(&["TapChangerControl"]) {
        let control = Fields::of(e);
        let voltage = Some("RegulatingControlModeKind.voltage");
        if control.enumeration("RegulatingControl.mode") != voltage
            || control.bool("RegulatingControl.enabled") != Some(true)
        {
            continue;
        }
        let Some(target) = control.f64("RegulatingControl.targetValue") else {
            continue;
        };
        let changers = g.from(mrid, "TapChanger.TapChangerControl");
        let values = |field: &str| -> Vec<f64> {
            (changers.iter())
                .filter_map(|tc| g.of(tc)?.f64(field))
                .collect()
        };
        let enabled = (changers.iter())
            .filter(|tc| g.is(tc, "TapChanger.controlEnabled", true))
            .count();
        let nominal: Vec<f64> = (g.to(mrid, "RegulatingControl.Terminal").iter())
            .flat_map(|t| g.to(t, "Terminal.ConnectivityNode"))
            .flat_map(|cn| g.to(cn, "ConnectivityNode.ConnectivityNodeContainer"))
            .flat_map(|level| nominal_voltages(g, level))
            .collect();
        let mut rows = 0;
        for svi in values("RatioTapChanger.stepVoltageIncrement") {
            for high in values("TapChanger.highStep") {
                for low in values("TapChanger.lowStep") {
                    for neutral in values("TapChanger.neutralStep") {
                        for nominal in &nominal {
                            let pu = target / nominal;
                            let within = pu >= 1.0 - (svi / 100.0) * (neutral - low)
                                && pu <= 1.0 + (svi / 100.0) * (high - neutral);
                            rows += usize::from(!within);
                        }
                    }
                }
            }
        }
        g.report(&TARGET_VALUE, Some(mrid), rows * enabled, out);
    }
}

/// A row for each pair of an equipment's terminals, one of them numbered 1, that has the
/// terminal at the boundary point.
fn tie_flow(g: &Graph, out: &mut Vec<Violation>) {
    let node = |t: &str| g.to(t, "Terminal.ConnectivityNode").first();
    for (mrid, e) in g.instances(&["BoundaryPoint"]) {
        let point = Fields::of(e);
        let excluded = point.bool("BoundaryPoint.isExcludedFromAreaInterchange") == Some(true);
        let mut rows = 0;
        for at in point.references("BoundaryPoint.ConnectivityNode") {
            for terminal in g.from(at, "Terminal.ConnectivityNode") {
                let flows = g.from(terminal, "TieFlow.Terminal").len();
                if excluded != (flows > 0) {
                    continue;
                }
                for equipment in g.to(terminal, "Terminal.ConductingEquipment") {
                    let terminals = g.from(equipment, "Terminal.ConductingEquipment");
                    for t1 in terminals.iter().filter(|t| sequence(g, t) == Some(1)) {
                        for t2 in terminals {
                            let (Some(a), Some(b)) = (node(t1), node(t2)) else {
                                continue;
                            };
                            if a != b && (t1 == terminal || t2 == terminal) {
                                rows += flows.max(1);
                            }
                        }
                    }
                }
            }
        }
        g.report(&TIE_FLOW, Some(mrid), rows, out);
    }
}

/// A row for each different value of an SvShuntCompensatorSections.
fn sections(g: &Graph, out: &mut Vec<Violation>) {
    for (mrid, e) in g.instances(&["LinearShuntCompensator", "NonlinearShuntCompensator"]) {
        let shunt = Fields::of(e);
        let Some(given) = shunt.f64("ShuntCompensator.sections") else {
            continue;
        };
        let Some(enabled) = shunt.bool("RegulatingCondEq.controlEnabled") else {
            continue;
        };
        let off = (g.to(mrid, "RegulatingCondEq.RegulatingControl").iter())
            .any(|rc| g.is(rc, "RegulatingControl.enabled", false));
        if (enabled && !off) || g.in_service(mrid) == 0 {
            continue;
        }
        let field = "SvShuntCompensatorSections.sections";
        let solved: BTreeSet<&str> = (g
            .from(mrid, "SvShuntCompensatorSections.ShuntCompensator")
            .iter())
        .filter_map(|sv| g.of(sv))
        .filter(|sv| sv.f64(field).is_some_and(|n| n != given))
        .map(|sv| sv.text(field))
        .collect();
        g.report(&SECTIONS, Some(mrid), solved.len(), out);
    }
}

/// A row for each TopologicalIsland of the node.
fn sv_voltage(g: &Graph, out: &mut Vec<Violation>) {
    for (mrid, _) in g.instances(&["TopologicalNode"]) {
        if g.from(mrid, "SvVoltage.TopologicalNode").is_empty() {
            let islands = g.from(mrid, "TopologicalIsland.TopologicalNodes").len();
            g.report(&SV_VOLTAGE, Some(mrid), islands, out);
        }
    }
}

/// Needs a terminal numbered 1 on the measured equipment, and both values given.
fn measurement_terminal(g: &Graph, out: &mut Vec<Violation>) {
    let classes = ["Analog", "Accumulator", "Discrete", "StringMeasurement"];
    for (mrid, e) in g.instances(&classes) {
        let m = Fields::of(e);
        if !m.has("Measurement.measurementType") {
            continue;
        }
        let positions = ["TapPosition", "SwitchPosition"];
        let position = positions.contains(&m.text("Measurement.measurementType"));
        let terminal = m.reference("Measurement.Terminal");
        for equipment in m.references("Measurement.PowerSystemResource") {
            let numbered = |n: i64| -> Vec<&str> {
                (g.from(equipment, "Terminal.ConductingEquipment").iter())
                    .filter(|t| sequence(g, t) == Some(n))
                    .copied()
                    .collect()
            };
            let (first, second, third) = (numbered(1), numbered(2), numbered(3));
            for t1 in &first {
                for t2 in or_unbound(&second) {
                    for t3 in or_unbound(&third) {
                        let fails = match terminal {
                            None => !position,
                            Some(t) => {
                                position
                                    || match (t2, t3) {
                                        (None, None) => t != *t1,
                                        (Some(t2), None) => t != *t1 && t != t2,
                                        (Some(t2), Some(t3)) => t != *t1 && t != t2 && t != t3,
                                        (None, Some(_)) => false,
                                    }
                            }
                        };
                        g.report(&MEASUREMENT, Some(mrid), usize::from(fails), out);
                    }
                }
            }
        }
    }
}

fn sequence(g: &Graph, terminal: &str) -> Option<i64> {
    g.of(terminal)?.i64("ACDCTerminal.sequenceNumber")
}

/// An `OPTIONAL`'s bindings: each value, or one row without.
fn or_unbound<'a>(values: &[&'a str]) -> Vec<Option<&'a str>> {
    if values.is_empty() {
        vec![None]
    } else {
        values.iter().copied().map(Some).collect()
    }
}

/// Goes through the ConnectivityNodes of both terminals, also to compare their
/// TopologicalNodes. A terminal without one is compared with every ConnectivityNode of the
/// model: its `OPTIONAL` leaves the variable free for the next pattern.
fn same_topological_node(g: &Graph, out: &mut Vec<Violation>) {
    let every: Vec<&str> = (g.instances(&["ConnectivityNode"]).iter())
        .flat_map(|(_, e)| Fields::of(e).references("ConnectivityNode.TopologicalNode"))
        .map(String::as_str)
        .collect();
    let nodes = |t: &str| match g.to(t, "Terminal.ConnectivityNode") {
        [] => every.clone(),
        _ => g.nodes(t),
    };
    for (mrid, _) in g.instances(&SWITCHES) {
        if !g.is(mrid, "Switch.retained", true) {
            continue;
        }
        let terminals = g.from(mrid, "Terminal.ConductingEquipment");
        let numbered = |n: i64| terminals.iter().filter(move |t| sequence(g, t) == Some(n));
        for t1 in numbered(1) {
            for t2 in numbered(2) {
                let node =
                    |t: &str| (g.to(t, "Terminal.TopologicalNode").first()).map(String::as_str);
                let direct = node(t1).is_some() && node(t1) == node(t2);
                let rows = (nodes(t1).iter())
                    .flat_map(|a| nodes(t2).into_iter().map(move |b| direct || *a == b))
                    .filter(|same| *same)
                    .count();
                g.report(&SAME_NODE, Some(mrid), rows, out);
            }
        }
    }
}

/// Reads the terminal's own TopologicalNode, not its ConnectivityNode's.
fn terminal_node(g: &Graph, out: &mut Vec<Violation>) {
    for (mrid, _) in g.instances(&["Terminal"]) {
        let controlled = !g.from(mrid, "RegulatingControl.Terminal").is_empty();
        if controlled && g.to(mrid, "Terminal.TopologicalNode").is_empty() {
            g.report(&TERMINAL_NODE, Some(mrid), 1, out);
        }
    }
}

/// A row for each pair of classes the two lines have.
fn mutual_coupling(g: &Graph, out: &mut Vec<Violation>) {
    let lines = |coupling: &str, field: &str| -> Vec<&String> {
        (g.to(coupling, field).iter())
            .flat_map(|t| g.to(t, "Terminal.ConductingEquipment"))
            .collect()
    };
    let types = |line: &str| -> Vec<&str> {
        (g.ds.entries.get(line).into_iter())
            .flat_map(|e| e.types().map(|t| t.qualified))
            .collect()
    };
    let line_like = |t: &&str| ["ACLineSegment", "Equipment"].contains(t);
    for (mrid, _) in g.instances(&["MutualCoupling"]) {
        for first in lines(mrid, "MutualCoupling.First_Terminal") {
            for second in lines(mrid, "MutualCoupling.Second_Terminal") {
                let (a, b) = (types(first), types(second));
                let rows = if first == second {
                    a.len() * b.len()
                } else {
                    let fine = |types: &[&str]| types.iter().filter(|t| line_like(t)).count();
                    a.len() * b.len() - fine(&a) * fine(&b)
                };
                g.report(&COUPLING, Some(mrid), rows, out);
            }
        }
    }
}

/// A sum for each class the terminals have, compared exactly.
fn net_interchange(g: &Graph, out: &mut Vec<Violation>) {
    for (mrid, e) in g.instances(&["ControlArea"]) {
        let area = Fields::of(e);
        if area.enumeration("ControlArea.type") != Some("ControlAreaTypeKind.Interchange") {
            continue;
        }
        let Some(value) = area.f64("ControlArea.netInterchange") else {
            continue;
        };
        let mut sums: BTreeMap<&str, f64> = BTreeMap::new();
        for flow in g.from(mrid, "TieFlow.ControlArea") {
            for terminal in g.to(flow, "TieFlow.Terminal") {
                let boundaries = (g.to(terminal, "Terminal.ConnectivityNode").iter())
                    .flat_map(|cn| g.from(cn, "BoundaryPoint.ConnectivityNode"))
                    .count();
                let power = (g.to(terminal, "Terminal.ConductingEquipment").iter())
                    .filter(|i| g.is_a(i, "EquivalentInjection"))
                    .filter_map(|i| g.of(i)?.f64("EquivalentInjection.p"));
                let Some(terminal) = g.ds.entries.get(terminal) else {
                    continue;
                };
                for p in power.flat_map(|p| std::iter::repeat_n(p, boundaries)) {
                    for class in terminal.types() {
                        *sums.entry(class.qualified).or_default() += p;
                    }
                }
            }
        }
        let rows = sums.values().filter(|sum| **sum != value).count();
        g.report(&INTERCHANGE, Some(mrid), rows, out);
    }
}

/// One machine in the whole model may have priority 1, also where it is merged from
/// several. `LIMIT 1`: at most one finding.
fn angle_reference(g: &Graph, out: &mut Vec<Violation>) {
    let machines: Vec<(&str, &Element)> = (g.instances(&["SynchronousMachine"]).into_iter())
        .filter(|(_, e)| Fields::of(e).i64("SynchronousMachine.referencePriority") == Some(1))
        .collect();
    // The machines are counted for each type they have.
    let mut by_type: HashMap<&str, usize> = HashMap::default();
    for (_, e) in &machines {
        for t in e.types() {
            *by_type.entry(t.qualified).or_default() += 1;
        }
    }
    let reference: Vec<&str> = (g.instances(&["TopologicalIsland"]).iter())
        .flat_map(|(_, e)| Fields::of(e).references("TopologicalIsland.AngleRefTopologicalNode"))
        .flat_map(|tn| g.from(tn, "TopologicalIsland.TopologicalNodes"))
        .copied()
        .collect();
    let fails = by_type.values().any(|n| *n != 1)
        || machines.iter().any(|(m, _)| {
            let own = g.equipment_islands(m);
            own.is_empty()
                || reference.is_empty()
                || own.iter().any(|a| reference.iter().any(|b| a != b))
        });
    if fails {
        g.report(&ANGLE_REFERENCE, None, 1, out);
    }
}

/// Reported on the island, once for each piece of equipment.
fn sv_status(g: &Graph, out: &mut Vec<Violation>) {
    for (island, e) in g.instances(&["TopologicalIsland"]) {
        let equipment: HashSet<&str> = (Fields::of(e)
            .references("TopologicalIsland.TopologicalNodes")
            .iter())
        .flat_map(|tn| g.from(tn, "ConnectivityNode.TopologicalNode"))
        .flat_map(|cn| g.from(cn, "Terminal.ConnectivityNode"))
        .flat_map(|t| g.to(t, "Terminal.ConductingEquipment"))
        .map(String::as_str)
        .filter(|eq| g.from(eq, "SvStatus.ConductingEquipment").is_empty())
        .collect();
        g.report(&SV_STATUS, Some(island), equipment.len(), out);
    }
}

fn sv_sections(g: &Graph, out: &mut Vec<Violation>) {
    let classes = ["LinearShuntCompensator", "NonlinearShuntCompensator"];
    for (mrid, e) in g.instances(&classes) {
        if g.in_service(mrid) > 0
            && !g.equipment_islands(mrid).is_empty()
            && (g.from(mrid, "SvShuntCompensatorSections.ShuntCompensator")).is_empty()
        {
            g.report(&SV_SECTIONS, Some(mrid), e.types().count(), out);
        }
    }
}

fn sv_power_flow(g: &Graph, out: &mut Vec<Violation>) {
    let classes = [
        "SynchronousMachine",
        "AsynchronousMachine",
        "StationSupply",
        "ConformLoad",
        "NonConformLoad",
        "EnergyConsumer",
        "EquivalentInjection",
        "LinearShuntCompensator",
        "NonlinearShuntCompensator",
        "StaticVarCompensator",
        "EnergySource",
        "ExternalNetworkInjection",
        "PowerElectronicsConnection",
    ];
    for (mrid, e) in g.instances(&classes) {
        let flow = (g.from(mrid, "Terminal.ConductingEquipment").iter())
            .any(|t| !g.from(t, "SvPowerFlow.Terminal").is_empty());
        if !flow {
            let rows = g.in_service(mrid) * g.equipment_islands(mrid).len() * e.types().count();
            g.report(&SV_POWER_FLOW, Some(mrid), rows, out);
        }
    }
}

/// Compares only where one kind of equipment has the control, and gives a row for each
/// terminal of it.
fn control_point(g: &Graph, out: &mut Vec<Violation>) {
    for (mrid, _) in g.instances(&["RegulatingControl", "TapChangerControl"]) {
        if !g.is(mrid, "RegulatingControl.enabled", true) {
            continue;
        }
        let through_end = |field: &str| -> Vec<&str> {
            (g.from(mrid, "TapChanger.TapChangerControl").iter())
                .flat_map(|tc| g.to(tc, field))
                .flat_map(|end| g.to(end, "TransformerEnd.Terminal"))
                .flat_map(|t| g.islands(t))
                .collect()
        };
        let ratio = through_end("RatioTapChanger.TransformerEnd");
        let phase = through_end("PhaseTapChanger.TransformerEnd");
        let equipment: Vec<&str> = (g.from(mrid, "RegulatingCondEq.RegulatingControl").iter())
            .flat_map(|eq| g.equipment_islands(eq))
            .collect();
        let only = match (ratio.is_empty(), phase.is_empty(), equipment.is_empty()) {
            (false, true, true) => ratio,
            (true, false, true) => phase,
            (true, true, false) => equipment,
            _ => continue,
        };
        let rows = (g.to(mrid, "RegulatingControl.Terminal").iter())
            .flat_map(|t| g.islands(t))
            .map(|own| only.iter().filter(|other| **other != own).count())
            .sum();
        g.report(&CONTROL_POINT, Some(mrid), rows, out);
    }
}

/// Reported on the node, for each control on it that has a target value and each mode that
/// fails. Target values are compared as written.
fn same_point(g: &Graph, out: &mut Vec<Violation>) {
    for (node, _) in g.instances(&["TopologicalNode"]) {
        let controls: Vec<Fields> = (g.from(node, "Terminal.TopologicalNode").iter())
            .flat_map(|t| g.from(t, "RegulatingControl.Terminal"))
            .filter_map(|rc| g.of(rc))
            .filter(|rc| rc.has("RegulatingControl.targetValue"))
            .collect();
        let mut targets: HashMap<&str, HashSet<&str>> = HashMap::default();
        for rc in &controls {
            if rc.bool("RegulatingControl.enabled") == Some(true)
                && let Some(mode) = rc.enumeration("RegulatingControl.mode")
            {
                let value = rc.text("RegulatingControl.targetValue");
                targets.entry(mode).or_default().insert(value);
            }
        }
        let modes = targets.values().filter(|t| t.len() > 1).count();
        g.report(&SAME_POINT, Some(node), modes * controls.len(), out);
    }
}
