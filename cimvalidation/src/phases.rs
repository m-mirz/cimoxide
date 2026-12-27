//! Rules for the classes of [`cimmodel::phases`]. They are our own: no profile
//! has these classes, so there is no SHACL or SPARQL for them. Checked is what a
//! solver needs: each phase once, a whole impedance matrix, and parts that add up
//! to what the balanced grid has.

use std::collections::{BTreeMap, BTreeSet};

use crate::Violation;
use crate::sparql::Fields;
use cimmodel::CimDataset;

/// How far the parts may be off the whole, MW and Mvar (1 W), or as a share
/// of it where that is more: files round each part by itself.
const TOLERANCE: f64 = 1e-6;

/// A class for what equipment has at one phase, and where its values are. A load
/// (`EnergyConsumer`) of 0.45 MW may have an `EnergyConsumerPhase` of 0.1 MW at A,
/// one of 0.2 MW at B and one of 0.15 MW at C.
struct PhaseClass {
    class: &'static str,
    /// The attribute that refers to the equipment.
    whole: &'static str,
    /// The attribute that names the phase.
    phase: &'static str,
    /// Attributes of the equipment, each with the one that adds up to it over the
    /// phases.
    sums: &'static [(&'static str, &'static str)],
}

const PHASE_CLASSES: &[PhaseClass] = &[
    PhaseClass {
        class: "ACLineSegmentPhase",
        whole: "ACLineSegmentPhase.ACLineSegment",
        phase: "ACLineSegmentPhase.phase",
        sums: &[],
    },
    PhaseClass {
        class: "EnergyConsumerPhase",
        whole: "EnergyConsumerPhase.EnergyConsumer",
        phase: "EnergyConsumerPhase.phase",
        sums: &[
            ("EnergyConsumer.p", "EnergyConsumerPhase.p"),
            ("EnergyConsumer.q", "EnergyConsumerPhase.q"),
        ],
    },
    PhaseClass {
        class: "LinearShuntCompensatorPhase",
        whole: "ShuntCompensatorPhase.ShuntCompensator",
        phase: "ShuntCompensatorPhase.phase",
        sums: &[],
    },
    PhaseClass {
        class: "PowerElectronicsConnectionPhase",
        whole: "PowerElectronicsConnectionPhase.PowerElectronicsConnection",
        phase: "PowerElectronicsConnectionPhase.phase",
        sums: &[
            (
                "PowerElectronicsConnection.p",
                "PowerElectronicsConnectionPhase.p",
            ),
            (
                "PowerElectronicsConnection.q",
                "PowerElectronicsConnectionPhase.q",
            ),
        ],
    },
    PhaseClass {
        class: "SwitchPhase",
        whole: "SwitchPhase.Switch",
        phase: "SwitchPhase.phaseSide1",
        sums: &[],
    },
];

/// The rules of the file by itself.
pub fn validate(dataset: &CimDataset) -> Vec<Violation> {
    let mut v = Vec::new();
    for of in PHASE_CLASSES {
        check_each_phase_once(dataset, of, &mut v);
    }
    check_matrices(dataset, &mut v);
    check_line_phases(dataset, &mut v);
    v
}

/// The rules that read the EQ and SSH files too.
pub fn validate_across(dataset: &CimDataset) -> Vec<Violation> {
    let mut v = Vec::new();
    for of in PHASE_CLASSES {
        check_sums(dataset, of, &mut v);
    }
    v
}

fn violation(rule: &str, object: &str, class: &str, property: &str, message: String) -> Violation {
    Violation {
        object_id: object.into(),
        rule_id: format!("ph:{rule}"),
        name: format!("PH:{rule}"),
        class: class.into(),
        property: property.into(),
        message,
        severity: "sh:Violation".into(),
        description: String::new(),
    }
}

fn of_class<'a>(
    dataset: &'a CimDataset,
    class: &'static str,
) -> impl Iterator<Item = Fields<'a>> + 'a {
    dataset
        .by_type
        .get(class)
        .into_iter()
        .flatten()
        .filter_map(move |mrid| Fields::get(dataset, mrid, class))
}

/// The parts of `class` by the whole they name.
fn by_whole<'a>(
    dataset: &'a CimDataset,
    class: &'static str,
    whole: &str,
) -> BTreeMap<&'a str, Vec<Fields<'a>>> {
    let mut out: BTreeMap<&str, Vec<Fields>> = BTreeMap::new();
    for part in of_class(dataset, class) {
        if let Some(whole) = part.reference(whole) {
            out.entry(whole).or_default().push(part);
        }
    }
    out
}

fn check_each_phase_once(dataset: &CimDataset, of: &PhaseClass, v: &mut Vec<Violation>) {
    for part in of_class(dataset, of.class) {
        for key in [of.whole, of.phase] {
            if part.reference(key).is_none() {
                v.push(violation(
                    &format!("{key}-required"),
                    part.id(),
                    of.class,
                    key,
                    "Missing required association or attribute.".into(),
                ));
            }
        }
    }
    for (whole, of_it) in by_whole(dataset, of.class, of.whole) {
        let mut seen = BTreeSet::new();
        for part in of_it {
            if let Some(phase) = part.enumeration(of.phase)
                && !seen.insert(phase)
            {
                v.push(violation(
                    &format!("{}-unique", of.phase),
                    part.id(),
                    of.class,
                    of.phase,
                    format!("Another part of {whole} has the phase {phase} too."),
                ));
            }
        }
    }
}

/// Every element of a matrix's lower triangle, once: a missing one is not the
/// same as zero, and a solver could not tell.
fn check_matrices(dataset: &CimDataset, v: &mut Vec<Violation>) {
    let elements = by_whole(
        dataset,
        "PhaseImpedanceData",
        "PhaseImpedanceData.PhaseImpedance",
    );
    for matrix in of_class(dataset, "PerLengthPhaseImpedance") {
        let mut fail = |message: String| {
            v.push(violation(
                "PerLengthPhaseImpedance-complete",
                matrix.id(),
                "PerLengthPhaseImpedance",
                "PhaseImpedanceData.PhaseImpedance",
                message,
            ));
        };
        let Some(n) = matrix
            .i64("PerLengthPhaseImpedance.conductorCount")
            .filter(|n| (1..=16).contains(n))
        else {
            fail("PerLengthPhaseImpedance.conductorCount is missing or no number of wires.".into());
            continue;
        };
        let mut missing: BTreeSet<(i64, i64)> = (1..=n)
            .flat_map(|row| (1..=row).map(move |column| (row, column)))
            .collect();
        for e in elements.get(matrix.id()).into_iter().flatten() {
            let at = (
                e.i64("PhaseImpedanceData.row"),
                e.i64("PhaseImpedanceData.column"),
            );
            let (Some(row), Some(column)) = at else {
                fail(format!("Its element {} has no row or column.", e.id()));
                continue;
            };
            if !missing.remove(&(row, column)) {
                fail(format!(
                    "Its element {} at row {row}, column {column} is there twice, or outside the \
                     lower triangle of {n} rows.",
                    e.id()
                ));
            }
        }
        if let Some((row, column)) = missing.first() {
            fail(format!(
                "{} of its elements missing, the first at row {row}, column {column}.",
                missing.len()
            ));
        }
    }
}

/// A line's wires are the rows of its matrix, each once.
fn check_line_phases(dataset: &CimDataset, v: &mut Vec<Violation>) {
    let wires = by_whole(
        dataset,
        "ACLineSegmentPhase",
        "ACLineSegmentPhase.ACLineSegment",
    );
    for (line, wires) in wires {
        let count = dataset
            .entries
            .get(line)
            .and_then(|l| Fields::of(l).reference("ACLineSegment.PerLengthImpedance"))
            .and_then(|z| Fields::get(dataset, z, "PerLengthPhaseImpedance"))
            .and_then(|z| z.i64("PerLengthPhaseImpedance.conductorCount"));
        let Some(n) = count else {
            continue;
        };
        let mut numbers: Vec<Option<i64>> = wires
            .iter()
            .map(|w| w.i64("ACLineSegmentPhase.sequenceNumber"))
            .collect();
        numbers.sort_unstable();
        if !numbers.iter().copied().eq((1..=n).map(Some)) {
            v.push(violation(
                "ACLineSegmentPhase.sequenceNumber-matrix",
                line,
                "ACLineSegment",
                "ACLineSegmentPhase.sequenceNumber",
                format!("The line's phases are not numbered 1 to {n}, as the rows of its matrix."),
            ));
        }
    }
}

fn check_sums(dataset: &CimDataset, of: &PhaseClass, v: &mut Vec<Violation>) {
    if of.sums.is_empty() {
        return;
    }
    for (whole, of_it) in by_whole(dataset, of.class, of.whole) {
        let Some(element) = dataset.entries.get(whole) else {
            continue;
        };
        for (total, share) in of.sums {
            // An absent value is not zero: nothing to compare then.
            let Some(total_value) = Fields::of(element).f64(total) else {
                continue;
            };
            let shares: Option<Vec<f64>> = of_it.iter().map(|p| p.f64(share)).collect();
            let Some(shares) = shares else {
                continue;
            };
            let sum: f64 = shares.iter().sum();
            let size = shares.iter().fold(1.0, |m: f64, s| m.max(s.abs()));
            if (sum - total_value).abs() > TOLERANCE * size {
                v.push(violation(
                    &format!("{share}-sum"),
                    whole,
                    element.type_name(),
                    total,
                    format!("Its phases add up to {sum}, not to its own {total_value}."),
                ));
            }
        }
    }
}
