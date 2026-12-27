//! Classes for unbalanced grids, which no CGMES profile has: loads, converters,
//! lines, switches and shunts phase by phase.
//!
//! They are the CIM's own (IEC 61970-301), in the namespace CGMES 3.0 uses, so a
//! file with them is standard CIM. They are described here rather than in RDFS,
//! as nothing but this library would read such a file, and [`extend`] adds them
//! to whichever CGMES class table is in force, generated or loaded.
//!
//! On disk they go to a file of their own, under the profile code [`CODE`]. It
//! adds to the other profiles and replaces nothing: EQ and SSH describe the
//! balanced grid, an `EnergyConsumer` with its whole power, and stay valid
//! CGMES without it. What belongs to an object of theirs, as a line's reference
//! to its impedance matrix, is a statement about it (`rdf:about`).
//!
//! Units are CGMES's: MW, Mvar, and per km. The CIM has lengths in metres, and
//! files of other tools have W, var and metres under the same names.

use crate::base::{AttrDef, AttrKind, ClassDef, EnumDef, EnumValueDef, Schema};

/// The profile code of the classes' file.
pub const CODE: &str = "PH";

/// What the file's header names as its profile. A name to compare, not an
/// address to open: files carry it, so it must not change.
pub const PROFILE: &str = "https://github.com/m-mirz/cimoxide/profiles/phases/1.0";

const CIM: &str = "http://iec.ch/TC57/CIM100#";
const ORIGINS: &[&str] = &[CODE];

/// A class of [`CLASSES`]: a [`ClassDef`] whose superclass is a name, since its
/// index is another one in every table.
struct New {
    local: &'static str,
    super_class: Option<&'static str>,
    concrete: bool,
    attrs: &'static [AttrDef],
    comment: &'static str,
}

const fn attr(
    id: &'static str,
    kind: AttrKind,
    range: &'static str,
    xsd: &'static str,
    comment: &'static str,
) -> AttrDef {
    AttrDef {
        id,
        ns: CIM,
        kind,
        range,
        is_list: false,
        used: true,
        xsd,
        value_ns: match kind {
            AttrKind::Enum => CIM,
            _ => "",
        },
        origins: ORIGINS,
        comment,
    }
}

const fn number(id: &'static str, range: &'static str, comment: &'static str) -> AttrDef {
    attr(id, AttrKind::Literal, range, "double", comment)
}

const fn integer(id: &'static str, comment: &'static str) -> AttrDef {
    attr(id, AttrKind::Literal, "Integer", "integer", comment)
}

const fn flag(id: &'static str, comment: &'static str) -> AttrDef {
    attr(id, AttrKind::Literal, "Boolean", "boolean", comment)
}

const fn to(id: &'static str, class: &'static str, comment: &'static str) -> AttrDef {
    attr(id, AttrKind::Association, class, "", comment)
}

const fn choice(id: &'static str, values: &'static str, comment: &'static str) -> AttrDef {
    attr(id, AttrKind::Enum, values, "", comment)
}

const CLASSES: &[New] = &[
    New {
        local: "ACLineSegmentPhase",
        super_class: Some("PowerSystemResource"),
        concrete: true,
        attrs: &[
            to(
                "ACLineSegmentPhase.ACLineSegment",
                "ACLineSegment",
                "The line the wire belongs to.",
            ),
            choice(
                "ACLineSegmentPhase.phase",
                "SinglePhaseKind",
                "The phase the wire connects at both ends.",
            ),
            integer(
                "ACLineSegmentPhase.sequenceNumber",
                "The wire's row and column in the line's impedance matrix, from 1.",
            ),
        ],
        comment: "One wire of a line. A line with any has the phases of these and no others; one \
                  without has all three.",
    },
    New {
        local: "EnergyConsumerPhase",
        super_class: Some("PowerSystemResource"),
        concrete: true,
        attrs: &[
            to(
                "EnergyConsumerPhase.EnergyConsumer",
                "EnergyConsumer",
                "The load it is a part of.",
            ),
            number(
                "EnergyConsumerPhase.p",
                "ActivePower",
                "Active power drawn from the grid, MW.",
            ),
            choice(
                "EnergyConsumerPhase.phase",
                "SinglePhaseKind",
                "In a star, the phase it connects to the neutral point; in a delta, the first of \
                 the two phases it connects, the other being the next one (A for A to B).",
            ),
            number(
                "EnergyConsumerPhase.q",
                "ReactivePower",
                "Reactive power drawn from the grid, Mvar.",
            ),
        ],
        comment: "The part of a load at one phase. The parts add up to the load's own power.",
    },
    New {
        local: "LinearShuntCompensatorPhase",
        super_class: Some("ShuntCompensatorPhase"),
        concrete: true,
        attrs: &[
            number(
                "LinearShuntCompensatorPhase.bPerSection",
                "Susceptance",
                "Susceptance of one section, S: to the neutral point in a star, between the two \
                 phases in a delta.",
            ),
            number(
                "LinearShuntCompensatorPhase.gPerSection",
                "Conductance",
                "Conductance of one section, S, as bPerSection.",
            ),
        ],
        comment: "One phase of a shunt whose sections are alike.",
    },
    New {
        local: "PerLengthImpedance",
        super_class: Some("PerLengthLineParameter"),
        concrete: false,
        attrs: &[],
        comment: "The impedance of a length of line, which lines can share.",
    },
    New {
        local: "PerLengthLineParameter",
        super_class: Some("IdentifiedObject"),
        concrete: false,
        attrs: &[],
        comment: "What describes a length of line, whichever line it is.",
    },
    New {
        local: "PerLengthPhaseImpedance",
        super_class: Some("PerLengthImpedance"),
        concrete: true,
        attrs: &[integer(
            "PerLengthPhaseImpedance.conductorCount",
            "The number of wires: rows and columns of the matrix.",
        )],
        comment: "The impedance and admittance of a line as a matrix over its wires, whose \
                  elements are its PhaseImpedanceData.",
    },
    New {
        local: "PhaseImpedanceData",
        // The CIM gives it none: it has no name and no mRID.
        super_class: None,
        concrete: true,
        attrs: &[
            to(
                "PhaseImpedanceData.PhaseImpedance",
                "PerLengthPhaseImpedance",
                "The matrix it is an element of.",
            ),
            number(
                "PhaseImpedanceData.b",
                "SusceptancePerLength",
                "Susceptance, S/km.",
            ),
            integer(
                "PhaseImpedanceData.column",
                "Its column, from 1 to its row: the matrix is symmetric, and its lower triangle \
                 is given.",
            ),
            number(
                "PhaseImpedanceData.g",
                "ConductancePerLength",
                "Conductance, S/km.",
            ),
            number(
                "PhaseImpedanceData.r",
                "ResistancePerLength",
                "Resistance, ohm/km.",
            ),
            integer(
                "PhaseImpedanceData.row",
                "Its row, from 1 to the matrix's conductorCount.",
            ),
            number(
                "PhaseImpedanceData.x",
                "ReactancePerLength",
                "Reactance, ohm/km.",
            ),
        ],
        comment: "One element of a line's impedance matrix.",
    },
    New {
        local: "PowerElectronicsConnectionPhase",
        super_class: Some("PowerSystemResource"),
        concrete: true,
        attrs: &[
            to(
                "PowerElectronicsConnectionPhase.PowerElectronicsConnection",
                "PowerElectronicsConnection",
                "The converter it is a part of.",
            ),
            number(
                "PowerElectronicsConnectionPhase.p",
                "ActivePower",
                "Active power drawn from the grid, MW: negative for one that feeds in.",
            ),
            choice(
                "PowerElectronicsConnectionPhase.phase",
                "SinglePhaseKind",
                "Its phase, as EnergyConsumerPhase.phase.",
            ),
            number(
                "PowerElectronicsConnectionPhase.q",
                "ReactivePower",
                "Reactive power drawn from the grid, Mvar.",
            ),
        ],
        comment: "The part of a converter at one phase. The parts add up to the converter's own \
                  power.",
    },
    New {
        local: "ShuntCompensatorPhase",
        super_class: Some("PowerSystemResource"),
        concrete: false,
        attrs: &[
            to(
                "ShuntCompensatorPhase.ShuntCompensator",
                "ShuntCompensator",
                "The shunt it is a part of.",
            ),
            integer(
                "ShuntCompensatorPhase.maximumSections",
                "The number of sections the phase has.",
            ),
            integer(
                "ShuntCompensatorPhase.normalSections",
                "The number of sections normally switched in.",
            ),
            choice(
                "ShuntCompensatorPhase.phase",
                "SinglePhaseKind",
                "Its phase, as EnergyConsumerPhase.phase.",
            ),
            number(
                "ShuntCompensatorPhase.sections",
                "Float",
                "The number of sections switched in.",
            ),
        ],
        comment: "One phase of a shunt.",
    },
    New {
        local: "SwitchPhase",
        super_class: Some("PowerSystemResource"),
        concrete: true,
        attrs: &[
            to(
                "SwitchPhase.Switch",
                "Switch",
                "The switch it is a pole of.",
            ),
            flag("SwitchPhase.closed", "Whether the pole is closed."),
            flag(
                "SwitchPhase.normalOpen",
                "Whether the pole is normally open.",
            ),
            choice(
                "SwitchPhase.phaseSide1",
                "SinglePhaseKind",
                "The phase at the switch's first terminal.",
            ),
            choice(
                "SwitchPhase.phaseSide2",
                "SinglePhaseKind",
                "The phase at the switch's second terminal.",
            ),
        ],
        comment: "One pole of a switch.",
    },
];

/// Attributes the CIM has on classes of CGMES, and CGMES leaves out.
const ON_CGMES: &[(&str, &[AttrDef])] = &[
    (
        "ACLineSegment",
        &[to(
            "ACLineSegment.PerLengthImpedance",
            "PerLengthImpedance",
            "The line's impedance per length, in place of the balanced one in EQ.",
        )],
    ),
    (
        "EnergyConsumer",
        &[choice(
            "EnergyConsumer.phaseConnection",
            "PhaseShuntConnectionKind",
            "How the load connects the phases.",
        )],
    ),
    (
        "ShuntCompensator",
        &[choice(
            "ShuntCompensator.phaseConnection",
            "PhaseShuntConnectionKind",
            "How the shunt connects the phases.",
        )],
    ),
];

/// What the new classes inherit and their file writes too.
const INHERITED: &[&str] = &[
    "IdentifiedObject.description",
    "IdentifiedObject.mRID",
    "IdentifiedObject.name",
];

const fn value(id: &'static str, comment: &'static str) -> EnumValueDef {
    EnumValueDef { id, comment }
}

const ENUMS: &[EnumDef] = &[
    EnumDef {
        ns: CIM,
        local: "PhaseShuntConnectionKind",
        comment: "How a load or shunt connects the phases.",
        values: &[
            value("PhaseShuntConnectionKind.D", "Delta."),
            value("PhaseShuntConnectionKind.G", "Connected to ground."),
            value("PhaseShuntConnectionKind.I", "Of a single phase."),
            value("PhaseShuntConnectionKind.Y", "Star."),
            value(
                "PhaseShuntConnectionKind.Yn",
                "Star with its neutral point brought out.",
            ),
        ],
    },
    EnumDef {
        ns: CIM,
        local: "SinglePhaseKind",
        comment: "One phase, or the neutral.",
        values: &[
            value("SinglePhaseKind.A", "Phase A."),
            value("SinglePhaseKind.B", "Phase B."),
            value("SinglePhaseKind.C", "Phase C."),
            value("SinglePhaseKind.N", "Neutral."),
            value("SinglePhaseKind.s1", "Secondary phase 1."),
            value("SinglePhaseKind.s2", "Secondary phase 2."),
        ],
    },
];

/// `schema`, a CGMES class table, with the classes of this module. What the
/// table already has stays as it is there.
///
/// New classes come after the present ones, whose indices the table's
/// superclasses are. Leaked, as a table read from RDFS is: once per process.
pub fn extend(schema: &'static Schema) -> &'static Schema {
    let mut classes: Vec<ClassDef> = schema.classes.iter().map(extended).collect();
    let present = classes.len();
    let new: Vec<&New> = CLASSES
        .iter()
        .filter(|n| !classes.iter().any(|c| c.local == n.local))
        .collect();
    for class in &new {
        let index = |name: &str| {
            let among_new = || new.iter().position(|n| n.local == name);
            (classes[..present].iter().position(|c| c.local == name))
                .or_else(|| Some(present + among_new()?))
        };
        let super_class = class.super_class.and_then(index);
        classes.push(ClassDef {
            ns: CIM,
            local: class.local,
            qualified: class.local,
            super_class,
            concrete: class.concrete,
            attrs: class.attrs,
            origins: ORIGINS,
            comment: class.comment,
        });
    }

    // Both are looked up by bisection.
    let mut enums: Vec<EnumDef> = Vec::new();
    for e in schema.enums.iter().chain(ENUMS) {
        if !enums.iter().any(|p| p.local == e.local) {
            enums.push(EnumDef { ..*e });
        }
    }
    enums.sort_by_key(|e| e.local);
    let mut profiles = schema.profiles.to_vec();
    if !profiles.iter().any(|(code, _)| *code == CODE) {
        profiles.push((CODE, PROFILE));
    }
    profiles.sort();

    Box::leak(Box::new(Schema {
        classes: Vec::leak(classes),
        profiles: Vec::leak(profiles),
        namespaces: schema.namespaces,
        enums: Vec::leak(enums),
    }))
}

/// A class of CGMES with the attributes [`ON_CGMES`] adds, and [`CODE`] among
/// the profiles of what the new classes inherit.
fn extended(class: &ClassDef) -> ClassDef {
    let added: Vec<&AttrDef> = ON_CGMES
        .iter()
        .filter(|(name, _)| *name == class.local)
        .flat_map(|(_, attrs)| *attrs)
        .filter(|a| class.attr(a.id).is_none())
        .collect();
    let inherited = class.attrs.iter().any(|a| INHERITED.contains(&a.id));
    if added.is_empty() && !inherited {
        return ClassDef { ..*class };
    }
    let with_code = |origins: &[&'static str]| -> &'static [&'static str] {
        let mut origins = origins.to_vec();
        origins.push(CODE);
        Vec::leak(origins)
    };
    let mut attrs: Vec<AttrDef> = class
        .attrs
        .iter()
        .map(|a| AttrDef {
            origins: match INHERITED.contains(&a.id) {
                true => with_code(a.origins),
                false => a.origins,
            },
            ..*a
        })
        .collect();
    attrs.extend(added.iter().map(|a| AttrDef { ..**a }));
    ClassDef {
        attrs: Vec::leak(attrs),
        origins: with_code(class.origins),
        ..*class
    }
}
