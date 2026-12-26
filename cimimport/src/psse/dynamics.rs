//! PSS/E dynamic data, the `.dyr` file beside a `.raw`: the models of machines
//! and their controls, for simulations in time. It names machines of the `.raw`
//! and means nothing without it.
//!
//! A record is a bus, a model's name, a machine's identifier and the model's
//! parameters, which only their place tells apart, up to a `/`. [`CONTROLS`] has
//! the controls that have a class of the same blocks in CGMES, with an attribute
//! for each parameter.
//!
//! - **Machines** are per unit of `MBASE` in PSS/E and of
//!   `RotatingMachine.ratedS` in CGMES, which is more where the machine gives
//!   more: inertia and impedances are then brought to that. Their resistance, and
//!   the reactance of a classical machine, are the power flow data's `ZSORCE`. A
//!   step-up transformer of the machine's own (`XTRAN`) is added to each
//!   reactance, as CGMES has no place for it.
//! - **Saturation** is given by its factors at 1.0 and 1.2 per unit. A round
//!   rotor has the same in both axes, and with salient poles there is none in the
//!   quadrature axis. That it counts there in the proportion of the reactances,
//!   (Xq - Xl) / (Xd - Xl), is in the block diagram of IEC 61970-302 as in PSS/E,
//!   and not in the factors. The curve through the two points, quadratic or a
//!   power, CGMES does not say.
//! - A classical machine without inertia is PSS/E's infinite bus, and CGMES asks
//!   for an inertia: it gets one that nothing moves, [`STIFF`].
//! - **The measured voltage's time constant** is an exciter's in PSS/E, and of a
//!   voltage compensator in CGMES.
//! - **Governors** are on `MBASE`, or on the turbine's rating if they have one.
//!
//! What has no class, or whose parameters say something its class cannot, is kept
//! as data. So is a stabilizer whose exciter is.

use std::collections::{HashMap, HashSet};

use super::parse::{PsseError, decoded};
use super::sequence::{MachineAt, Places};
use crate::build::Builder;
use crate::source::{Fields, Report, SourceRecord, Value, named};

/// The voltage, per unit, above which a stabilizer without a cutoff is cut off.
const NEVER: f64 = 999.0;

/// The inertia constant, in seconds, of a machine that holds its speed.
pub const STIFF: f64 = 1e6;

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub bus: u64,
    /// The model's name, in capitals.
    pub model: String,
    /// The machine's identifier.
    pub id: String,
    pub parameters: Vec<String>,
}

/// The records of a file, as written.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dynamics {
    pub records: Vec<Record>,
    /// Those that begin with no bus, model and identifier, by the line they are
    /// at: other programs write events so, and PSS/E has none.
    pub others: Vec<(usize, Vec<String>)>,
}

/// Reads the `.dyr` file `bytes`.
pub fn parse(bytes: &[u8]) -> Result<Dynamics, PsseError> {
    let text = decoded(bytes);
    let mut out = Dynamics::default();
    let (mut fields, mut start): (Vec<String>, usize) = (Vec::new(), 0);
    for (i, line) in text.lines().enumerate() {
        // Between records a line that begins with the mark is a comment.
        if fields.is_empty() && line.trim_start().starts_with('/') {
            continue;
        }
        let mut rest = line;
        loop {
            let (before, after) = to_mark(rest);
            if fields.is_empty() {
                start = i + 1;
            }
            split(before, &mut fields);
            let Some(after) = after else { break };
            if !fields.is_empty() {
                out.add(std::mem::take(&mut fields), start);
            }
            rest = after;
        }
    }
    // Some files end without a last mark.
    if !fields.is_empty() {
        out.add(fields, start);
    }
    if out.records.is_empty() {
        let why = "no record begins with a bus number, a model and an identifier";
        return Err(PsseError::NotDyr(why.into()));
    }
    Ok(out)
}

/// What is before a record's end mark, and after it if there is one. In quotes
/// it is no mark.
fn to_mark(line: &str) -> (&str, Option<&str>) {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            '/' if !quoted => return (&line[..i], Some(&line[i + 1..])),
            _ => {}
        }
    }
    (line, None)
}

/// Adds the fields of `text`, which blanks, a comma or both are between. Two
/// commas have an empty one between them, so that those after keep their place.
fn split(text: &str, fields: &mut Vec<String>) {
    let mut chars = text.chars().peekable();
    let mut comma = false;
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || c == ',' {
            if c == ',' && std::mem::replace(&mut comma, true) {
                fields.push(String::new());
            }
            chars.next();
            continue;
        }
        comma = false;
        let mut field = String::new();
        if c == '\'' {
            chars.next();
            field.extend(chars.by_ref().take_while(|&c| c != '\''));
        } else {
            while let Some(c) = chars.next_if(|&c| !c.is_whitespace() && c != ',') {
                field.push(c);
            }
        }
        fields.push(field.trim().to_string());
    }
}

impl Dynamics {
    fn add(&mut self, fields: Vec<String>, line: usize) {
        let record = match &fields[..] {
            [bus, model, id, parameters @ ..] => bus.parse().ok().map(|bus| Record {
                bus,
                model: model.to_uppercase(),
                id: id.clone(),
                parameters: parameters.to_vec(),
            }),
            _ => None,
        };
        match record {
            Some(record) => self.records.push(record),
            None => self.others.push((line, fields)),
        }
    }
}

/// A number as Fortran writes it: `1.5D-2` too.
fn number(text: &str) -> Option<f64> {
    let value: f64 = text.replace(['d', 'D'], "e").parse().ok()?;
    value.is_finite().then_some(value)
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Exciter,
    Governor,
    Stabilizer,
}

/// Where a parameter goes.
#[derive(Clone, Copy)]
enum To {
    /// The attribute of this name.
    Num(&'static str),
    /// The attribute of this name, but 0 has the program choose, which the class
    /// cannot say.
    Given(&'static str),
    /// One that is true for 1 and false for this other value.
    Flag(&'static str, i64),
    /// One with an enumeration's value for each number.
    Kind(&'static str, &'static [(i64, &'static str)]),
    /// A stabilizer's input, by PSS/E's number of the signal.
    Signal(&'static str),
    /// The bus of the input before it, if it is another than the machine's.
    Bus,
    /// The time constant of the measured voltage.
    Measured,
    /// The rating of the turbine, if not 0.
    Rating,
    /// Nothing: the class has no such parameter, and another value than 0 is one
    /// it cannot have.
    Zero,
    /// Nothing: it says how a model joins in that a power flow case does not have.
    Unused,
}

use To::{Bus, Flag, Given, Kind, Measured, Num, Rating, Signal, Unused, Zero};

/// A model with a class of its own.
struct Control {
    name: &'static str,
    class: &'static str,
    role: Role,
    /// PSS/E's name of each parameter, in order, and where it goes.
    parameters: &'static [(&'static str, To)],
    /// What the class has besides.
    besides: &'static [(&'static str, &'static str)],
}

const DROOP: &[(i64, &str)] = &[
    (1, "DroopSignalFeedbackKind.electricalPower"),
    (0, "DroopSignalFeedbackKind.none"),
    (-1, "DroopSignalFeedbackKind.fuelValveStroke"),
    (-2, "DroopSignalFeedbackKind.governorOutput"),
];

/// PSS/E's numbers of a stabilizer's input: the signal, and what it is called of
/// another bus.
const SIGNALS: [(&str, Option<&str>); 6] = [
    ("rotorAngularFrequencyDeviation", None),
    ("busFrequencyDeviation", Some("remoteBusFrequencyDeviation")),
    ("generatorElectricalPower", None),
    ("generatorAcceleratingPower", None),
    ("busVoltage", Some("remoteBusVoltage")),
    ("busVoltageDerivative", Some("remotePuBusVoltageDerivative")),
];

const CONTROLS: &[Control] = &[
    Control {
        name: "SEXS",
        class: "ExcSEXS",
        role: Role::Exciter,
        parameters: &[
            ("TATB", Num("tatb")),
            ("TB", Num("tb")),
            ("K", Num("k")),
            ("TE", Num("te")),
            ("EMIN", Num("emin")),
            ("EMAX", Num("emax")),
        ],
        // Its PI controller is off, and the clipping after the limits is theirs.
        besides: &[
            ("tc", "0"),
            ("kc", "0"),
            ("efdmin", "=emin"),
            ("efdmax", "=emax"),
        ],
    },
    Control {
        name: "SCRX",
        class: "ExcSCRX",
        role: Role::Exciter,
        parameters: &[
            ("TATB", Num("tatb")),
            ("TB", Num("tb")),
            ("K", Num("k")),
            ("TE", Num("te")),
            ("EMIN", Num("emin")),
            ("EMAX", Num("emax")),
            ("CSWITCH", Flag("cswitch", 0)),
            ("RCRFD", Num("rcrfd")),
        ],
        besides: &[],
    },
    Control {
        name: "EXPIC1",
        class: "ExcPIC",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("KA", Num("ka")),
            ("TA1", Num("ta1")),
            ("VR1", Num("vr1")),
            ("VR2", Num("vr2")),
            ("TA2", Num("ta2")),
            ("TA3", Num("ta3")),
            ("TA4", Num("ta4")),
            ("VRMAX", Num("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("KF", Num("kf")),
            ("TF1", Num("tf1")),
            ("TF2", Num("tf2")),
            ("EFDMAX", Num("efdmax")),
            ("EFDMIN", Num("efdmin")),
            ("KE", Num("ke")),
            ("TE", Num("te")),
            ("E1", Num("e1")),
            ("SE1", Num("se1")),
            ("E2", Num("e2")),
            ("SE2", Num("se2")),
            ("KP", Num("kp")),
            ("KI", Num("ki")),
            ("KC", Num("kc")),
        ],
        besides: &[],
    },
    Control {
        name: "ESST4B",
        class: "ExcIEEEST4B",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("KPR", Num("kpr")),
            ("KIR", Num("kir")),
            ("VRMAX", Num("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("TA", Num("ta")),
            ("KPM", Num("kpm")),
            ("KIM", Num("kim")),
            ("VMMAX", Num("vmmax")),
            ("VMMIN", Num("vmmin")),
            ("KG", Num("kg")),
            ("KP", Num("kp")),
            ("KI", Num("ki")),
            ("VBMAX", Num("vbmax")),
            ("KC", Num("kc")),
            ("XL", Num("xl")),
            ("THETAP", Num("thetap")),
        ],
        besides: &[],
    },
    Control {
        name: "ESAC1A",
        class: "ExcIEEEAC1A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("TB", Num("tb")),
            ("TC", Num("tc")),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("VAMAX", Num("vamax")),
            ("VAMIN", Num("vamin")),
            ("TE", Num("te")),
            ("KF", Num("kf")),
            ("TF", Num("tf")),
            ("KC", Num("kc")),
            ("KD", Num("kd")),
            ("KE", Num("ke")),
            ("E1", Num("ve1")),
            ("SE1", Num("seve1")),
            ("E2", Num("ve2")),
            ("SE2", Num("seve2")),
            ("VRMAX", Num("vrmax")),
            ("VRMIN", Num("vrmin")),
        ],
        besides: &[],
    },
    Control {
        name: "ESST1A",
        class: "ExcIEEEST1A",
        role: Role::Exciter,
        parameters: &[
            ("UEL", Unused),
            ("VOS", Flag("pssin", 2)),
            ("TR", Measured),
            ("VIMAX", Num("vimax")),
            ("VIMIN", Num("vimin")),
            ("TC", Num("tc")),
            ("TB", Num("tb")),
            ("TC1", Num("tc1")),
            ("TB1", Num("tb1")),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("VAMAX", Num("vamax")),
            ("VAMIN", Num("vamin")),
            ("VRMAX", Num("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("KC", Num("kc")),
            ("KF", Num("kf")),
            ("TF", Num("tf")),
            ("KLR", Num("klr")),
            ("ILR", Num("ilr")),
        ],
        // No limiter is converted that could give a signal.
        besides: &[("uelin", "ExcIEEEST1AUELselectorKind.ignoreUELsignal")],
    },
    Control {
        name: "ESST3A",
        class: "ExcIEEEST3A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("VIMAX", Num("vimax")),
            ("VIMIN", Num("vimin")),
            ("KM", Num("km")),
            ("TC", Num("tc")),
            ("TB", Num("tb")),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("VRMAX", Num("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("KG", Num("kg")),
            ("KP", Num("kp")),
            ("KI", Num("ki")),
            ("VBMAX", Num("vbmax")),
            ("KC", Num("kc")),
            ("XL", Num("xl")),
            ("VGMAX", Num("vgmax")),
            ("THETAP", Num("thetap")),
            ("TM", Num("tm")),
            ("VMMAX", Num("vmmax")),
            ("VMMIN", Num("vmmin")),
        ],
        besides: &[],
    },
    Control {
        name: "EXST1",
        class: "ExcST1A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("VIMAX", Num("vimax")),
            ("VIMIN", Num("vimin")),
            ("TC", Num("tc")),
            ("TB", Num("tb")),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("VRMAX", Num("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("KC", Num("kc")),
            ("KF", Num("kf")),
            ("TF", Num("tf")),
        ],
        // The class has more: a second lead and lag, limits before the last ones, a
        // current limiter and a reactance, here all without effect.
        besides: &[
            ("tc1", "0"),
            ("tb1", "0"),
            ("vamax", "999"),
            ("vamin", "-999"),
            ("klr", "0"),
            ("ilr", "0"),
            ("xe", "0"),
        ],
    },
    Control {
        name: "ESAC6A",
        class: "ExcIEEEAC6A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("TK", Num("tk")),
            ("TB", Num("tb")),
            ("TC", Num("tc")),
            ("VAMAX", Num("vamax")),
            ("VAMIN", Num("vamin")),
            ("VRMAX", Num("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("TE", Num("te")),
            ("VFELIM", Num("vfelim")),
            ("KH", Num("kh")),
            ("VHMAX", Num("vhmax")),
            ("TH", Num("th")),
            ("TJ", Num("tj")),
            ("KC", Num("kc")),
            ("KD", Num("kd")),
            ("KE", Num("ke")),
            ("E1", Num("ve1")),
            ("SE1", Num("seve1")),
            ("E2", Num("ve2")),
            ("SE2", Num("seve2")),
        ],
        besides: &[],
    },
    Control {
        name: "ESDC1A",
        class: "ExcIEEEDC1A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("TB", Num("tb")),
            ("TC", Num("tc")),
            ("VRMAX", Given("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("KE", Num("ke")),
            ("TE", Num("te")),
            ("KF", Num("kf")),
            ("TF1", Num("tf")),
            ("SWITCH", Zero),
            ("E1", Num("efd1")),
            ("SE1", Num("seefd1")),
            ("E2", Num("efd2")),
            ("SE2", Num("seefd2")),
        ],
        // The exciter's output does not go below 0 in PSS/E. A limiter's signal,
        // of which there is none, would be at the gate.
        besides: &[("exclim", "true"), ("uelin", "true")],
    },
    Control {
        name: "ESDC2A",
        class: "ExcIEEEDC2A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("TB", Num("tb")),
            ("TC", Num("tc")),
            ("VRMAX", Given("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("KE", Num("ke")),
            ("TE", Num("te")),
            ("KF", Num("kf")),
            ("TF1", Num("tf")),
            ("SWITCH", Zero),
            ("E1", Num("efd1")),
            ("SE1", Num("seefd1")),
            ("E2", Num("efd2")),
            ("SE2", Num("seefd2")),
        ],
        // As with ESDC1A, but here the limit is a number.
        besides: &[("exclim", "0"), ("uelin", "true")],
    },
    Control {
        name: "EXAC2",
        class: "ExcAC2A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("TB", Num("tb")),
            ("TC", Num("tc")),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("VAMAX", Num("vamax")),
            ("VAMIN", Num("vamin")),
            ("KB", Num("kb1")),
            ("VRMAX", Num("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("TE", Num("te")),
            ("KL", Num("kl")),
            ("KH", Num("kh")),
            ("KF", Num("kf")),
            ("TF", Num("tf")),
            ("KC", Num("kc")),
            ("KD", Num("kd")),
            ("KE", Num("ke")),
            ("VLR", Num("vlr")),
            ("E1", Num("ve1")),
            ("SE1", Num("seve1")),
            ("E2", Num("ve2")),
            ("SE2", Num("seve2")),
        ],
        // PSS/E has the gain behind the gate of the current limiter, where the
        // class's diagram has Kb1. A Vfemax of 0 is no limit, as the limiter itself
        // is there, at the lower gate. The upper one is for a signal there is none of.
        besides: &[
            ("kb", "1"),
            ("kl1", "1"),
            ("ks", "0"),
            ("vfemax", "0"),
            ("hvgate", "false"),
            ("lvgate", "true"),
        ],
    },
    Control {
        name: "IEEEX1",
        class: "ExcIEEEDC1A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("TB", Num("tb")),
            ("TC", Num("tc")),
            ("VRMAX", Given("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("KE", Num("ke")),
            ("TE", Num("te")),
            ("KF", Num("kf")),
            ("TF1", Num("tf")),
            ("SWITCH", Zero),
            ("E1", Num("efd1")),
            ("SE1", Num("seefd1")),
            ("E2", Num("efd2")),
            ("SE2", Num("seefd2")),
        ],
        // Unlike ESDC1A, the exciter's output may go below 0, and a limiter's signal
        // would be added to the error.
        besides: &[("exclim", "false"), ("uelin", "false")],
    },
    Control {
        name: "IEEET1",
        class: "ExcIEEEDC1A",
        role: Role::Exciter,
        parameters: &[
            ("TR", Measured),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("VRMAX", Given("vrmax")),
            ("VRMIN", Num("vrmin")),
            ("KE", Num("ke")),
            ("TE", Num("te")),
            ("KF", Num("kf")),
            ("TF", Num("tf")),
            ("SWITCH", Zero),
            ("E1", Num("efd1")),
            ("SE1", Num("seefd1")),
            ("E2", Num("efd2")),
            ("SE2", Num("seefd2")),
        ],
        // As IEEEX1, without its lead and lag.
        besides: &[
            ("tb", "0"),
            ("tc", "0"),
            ("exclim", "false"),
            ("uelin", "false"),
        ],
    },
    Control {
        name: "TGOV1",
        class: "GovSteam0",
        role: Role::Governor,
        parameters: &[
            ("R", Num("r")),
            ("T1", Num("t1")),
            ("VMAX", Num("vmax")),
            ("VMIN", Num("vmin")),
            ("T2", Num("t2")),
            ("T3", Num("t3")),
            ("DT", Num("dt")),
        ],
        besides: &[],
    },
    Control {
        name: "GAST",
        class: "GovGAST",
        role: Role::Governor,
        parameters: &[
            ("R", Num("r")),
            ("T1", Num("t1")),
            ("T2", Num("t2")),
            ("T3", Num("t3")),
            ("AT", Num("at")),
            ("KT", Num("kt")),
            ("VMAX", Num("vmax")),
            ("VMIN", Num("vmin")),
            ("DTURB", Num("dturb")),
        ],
        besides: &[],
    },
    Control {
        name: "HYGOV",
        class: "GovHydro1",
        role: Role::Governor,
        parameters: &[
            ("R", Num("rperm")),
            ("RTEMP", Num("rtemp")),
            ("TR", Num("tr")),
            ("TF", Num("tf")),
            ("TG", Num("tg")),
            ("VELM", Num("velm")),
            ("GMAX", Num("gmax")),
            ("GMIN", Num("gmin")),
            ("TW", Num("tw")),
            ("AT", Num("at")),
            ("DTURB", Num("dturb")),
            ("QNL", Num("qnl")),
        ],
        // PSS/E has the head per unit of the dam's.
        besides: &[("hdam", "1")],
    },
    Control {
        name: "IEEEG1",
        class: "GovSteamIEEE1",
        role: Role::Governor,
        parameters: &[
            // A second machine on another shaft, which the class has no place for.
            ("JBUS", Zero),
            ("M", Zero),
            ("K", Num("k")),
            ("T1", Num("t1")),
            ("T2", Num("t2")),
            ("T3", Num("t3")),
            ("UO", Num("uo")),
            ("UC", Num("uc")),
            ("PMAX", Num("pmax")),
            ("PMIN", Num("pmin")),
            ("T4", Num("t4")),
            ("K1", Num("k1")),
            ("K2", Num("k2")),
            ("T5", Num("t5")),
            ("K3", Num("k3")),
            ("K4", Num("k4")),
            ("T6", Num("t6")),
            ("K5", Num("k5")),
            ("K6", Num("k6")),
            ("T7", Num("t7")),
            ("K7", Num("k7")),
            ("K8", Num("k8")),
        ],
        besides: &[],
    },
    Control {
        name: "IEESGO",
        class: "GovSteamSGO",
        role: Role::Governor,
        parameters: &[
            ("T1", Num("t1")),
            ("T2", Num("t2")),
            ("T3", Num("t3")),
            ("T4", Num("t4")),
            ("T5", Num("t5")),
            ("T6", Num("t6")),
            ("K1", Num("k1")),
            ("K2", Num("k2")),
            ("K3", Num("k3")),
            ("PMAX", Num("pmax")),
            ("PMIN", Num("pmin")),
        ],
        besides: &[],
    },
    Control {
        name: "GGOV1",
        class: "GovCT1",
        role: Role::Governor,
        parameters: &[
            ("RSELECT", Kind("rselect", DROOP)),
            ("FLAG", Flag("wfspd", 0)),
            ("R", Num("r")),
            ("TPELEC", Num("tpelec")),
            ("MAXERR", Num("maxerr")),
            ("MINERR", Num("minerr")),
            ("KPGOV", Num("kpgov")),
            ("KIGOV", Num("kigov")),
            ("KDGOV", Num("kdgov")),
            ("TDGOV", Num("tdgov")),
            ("VMAX", Num("vmax")),
            ("VMIN", Num("vmin")),
            ("TACT", Num("tact")),
            ("KTURB", Num("kturb")),
            ("WFNL", Num("wfnl")),
            ("TB", Num("tb")),
            ("TC", Num("tc")),
            ("TENG", Num("teng")),
            ("TFLOAD", Num("tfload")),
            ("KPLOAD", Num("kpload")),
            ("KILOAD", Num("kiload")),
            ("LDREF", Num("ldref")),
            ("DM", Num("dm")),
            ("ROPEN", Num("ropen")),
            ("RCLOSE", Num("rclose")),
            ("KIMW", Num("kimw")),
            ("ASET", Num("aset")),
            ("KA", Num("ka")),
            ("TA", Num("ta")),
            ("TRATE", Rating),
            ("DB", Num("db")),
            ("TSA", Num("tsa")),
            ("TSB", Num("tsb")),
            ("RUP", Num("rup")),
            ("RDOWN", Num("rdown")),
        ],
        besides: &[],
    },
    Control {
        name: "IEEEST",
        class: "Pss1A",
        role: Role::Stabilizer,
        parameters: &[
            ("ICS", Signal("inputSignalType")),
            ("IB", Bus),
            ("A1", Num("a1")),
            ("A2", Num("a2")),
            ("A3", Num("a3")),
            ("A4", Num("a4")),
            ("A5", Num("a5")),
            ("A6", Num("a6")),
            ("T1", Num("t1")),
            ("T2", Num("t2")),
            ("T3", Num("t3")),
            ("T4", Num("t4")),
            ("T5", Num("t5")),
            ("T6", Num("t6")),
            ("KS", Num("ks")),
            ("LSMAX", Num("vrmax")),
            ("LSMIN", Num("vrmin")),
            ("VCU", Num("vcu")),
            ("VCL", Num("vcl")),
        ],
        // By IEC 61970-302 the class's filter is this one, 1 + A5 s + A6 s2 over
        // (1 + A1 s + A2 s2)(1 + A3 s + A4 s2), with one more denominator.
        besides: &[("a7", "0"), ("a8", "0"), ("kd", "false"), ("tdelay", "0")],
    },
    Control {
        name: "ST2CUT",
        class: "Pss2ST",
        role: Role::Stabilizer,
        parameters: &[
            ("ICS1", Signal("inputSignal1Type")),
            ("IB1", Bus),
            ("ICS2", Signal("inputSignal2Type")),
            ("IB2", Bus),
            ("K1", Num("k1")),
            ("K2", Num("k2")),
            ("T1", Num("t1")),
            ("T2", Num("t2")),
            ("T3", Num("t3")),
            ("T4", Num("t4")),
            ("T5", Num("t5")),
            ("T6", Num("t6")),
            ("T7", Num("t7")),
            ("T8", Num("t8")),
            ("T9", Num("t9")),
            ("T10", Num("t10")),
            ("LSMAX", Num("lsmax")),
            ("LSMIN", Num("lsmin")),
            ("VCU", Num("vcu")),
            ("VCL", Num("vcl")),
        ],
        besides: &[],
    },
    Control {
        name: "STAB2A",
        class: "PssSTAB2A",
        role: Role::Stabilizer,
        parameters: &[
            ("K2", Num("k2")),
            ("T2", Num("t2")),
            ("K3", Num("k3")),
            ("T3", Num("t3")),
            ("K4", Num("k4")),
            ("K5", Num("k5")),
            ("T5", Num("t5")),
            ("HLIM", Num("hlim")),
        ],
        besides: &[],
    },
];

const CLASSICAL: &[&str] = &["H", "D"];
const ROUND: &[&str] = &[
    "TD10", "TD20", "TQ10", "TQ20", "H", "D", "XD", "XQ", "XD1", "XQ1", "XD2", "XL", "S10", "S12",
];
const SALIENT: &[&str] = &[
    "TD10", "TD20", "TQ20", "H", "D", "XD", "XQ", "XD1", "XD2", "XL", "S10", "S12",
];

/// The names of a machine model's parameters, in order.
fn machine_model(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "GENCLS" => Some(CLASSICAL),
        "GENROU" | "GENROE" => Some(ROUND),
        "GENSAL" | "GENSAE" => Some(SALIENT),
        _ => None,
    }
}

/// Of a record that is of no machine model or has not its parameters: none.
fn machine_values(record: &Record) -> Option<(&'static [&'static str], Vec<f64>)> {
    let names = machine_model(&record.model)?;
    let values = numbers(record)?;
    (values.len() == names.len()).then_some((names, values))
}

fn numbers(record: &Record) -> Option<Vec<f64>> {
    record.parameters.iter().map(|p| number(p)).collect()
}

/// `record` as data, its parameters by their names in PSS/E, or by their place
/// from 1 where that has none here.
fn kept(record: &Record) -> SourceRecord {
    let known = CONTROLS.iter().find(|c| c.name == record.model);
    let mut names: Vec<&str> = match (machine_model(&record.model), known) {
        (Some(names), _) => names.to_vec(),
        (_, Some(c)) => c.parameters.iter().map(|(name, _)| *name).collect(),
        _ => Vec::new(),
    };
    if names.len() != record.parameters.len() {
        names.clear();
    }
    let key = format!("{} {}", record.bus, record.id);
    SourceRecord::new(&record.model, key, fields(&record.parameters, &names))
}

/// `values` by `names`, or by their place from 1 where there is none.
fn fields(values: &[String], names: &[&str]) -> Fields {
    let field = |(i, text): (usize, &String)| {
        let name = match names.get(i) {
            Some(name) => name.to_string(),
            None => (i + 1).to_string(),
        };
        let value = match number(text) {
            Some(value) => Value::Number(value),
            None => Value::Text(text.clone()),
        };
        (name, value)
    };
    values.iter().enumerate().map(field).collect()
}

/// A machine whose model is written, as its controls need it.
struct Written<'a> {
    /// The object of its model.
    id: String,
    at: &'a MachineAt,
    /// Whether the model has a field for an exciter.
    detailed: bool,
}

type Key = (u64, String);

/// Writes `data` into the model of the power flow data, whose objects are `at`.
/// Whether there is any object of it.
pub(super) fn write(b: &mut Builder, report: &mut Report, data: &Dynamics, at: &Places) -> bool {
    let machines = machines(b, report, data, at);
    let (mut exciters, mut seen) = (HashMap::new(), HashSet::new());
    let (mut lost, mut unfit, mut unattached) = (Vec::new(), Vec::new(), Vec::new());
    let mut chosen = 0;
    // A stabilizer needs its exciter, which may be after it in the file.
    for stabilizers in [false, true] {
        for record in &data.records {
            if machine_model(&record.model).is_some() {
                continue;
            }
            let key = (record.bus, record.id.clone());
            let source = || {
                let of = at.machines.get(&key).map(|m| &m.id);
                kept(record).at(of)
            };
            let Some(control) = CONTROLS.iter().find(|c| c.name == record.model) else {
                if !stabilizers {
                    lost.push(source());
                }
                continue;
            };
            if (control.role == Role::Stabilizer) != stabilizers {
                continue;
            }
            let on = match control.role {
                Role::Exciter => machines.get(&key).filter(|m| m.detailed).map(|m| &m.id),
                Role::Governor => machines.get(&key).map(|m| &m.id),
                Role::Stabilizer => exciters.get(&key),
            };
            let (Some(machine), Some(on)) = (machines.get(&key), on) else {
                unattached.push(source());
                continue;
            };
            let kind = match control.role {
                Role::Exciter => "exciter",
                Role::Governor => "governor",
                Role::Stabilizer => "stabilizer",
            };
            let Some(values) = control_values(control, record, machine.at, at) else {
                unfit.push(source());
                continue;
            };
            if !seen.insert((key.clone(), kind)) {
                unattached.push(source());
                continue;
            }
            // IEC 61970-302 has the constant chosen too, but for the regulator to
            // begin at 0. PSS/E has it begin at a tenth of its limit.
            let ke = values.numbers.iter().any(|&(a, v)| a == "ke" && v == 0.0);
            chosen += usize::from(ke && control.class.starts_with("ExcIEEEDC"));
            let object = write_control(b, control, &values, (machine.at, on), kind);
            if control.role == Role::Exciter {
                exciters.insert(key, object);
            }
        }
    }
    report.note(
        chosen,
        "DC exciter(s) with a KE of 0, which PSS/E computes from the operating point: written as \
         0, from which another program may compute a slightly different one",
    );
    let mut models: Vec<&str> = lost.iter().map(|r| r.table.as_str()).collect();
    models.sort_unstable();
    models.dedup();
    let which = format!(
        "record(s) of dynamic data of models that CGMES has no class for, or none that is known \
         to be the same: {}",
        models.join(", ")
    );
    report.lose(lost, &which);
    report.lose(
        unfit,
        "record(s) of dynamic data whose parameters say what the model's class in CGMES cannot, \
         or are not as many as the model has",
    );
    report.lose(
        unattached,
        "record(s) of dynamic data without the machine or, of a stabilizer, the exciter that they \
         are of, or a second of a kind",
    );
    let others = data.others.iter();
    let others = others.map(|(line, values)| SourceRecord::new("dyr", line, fields(values, &[])));
    report.lose(
        others.collect(),
        "record(s) among the dynamic data that begin with no bus, model and identifier",
    );
    !machines.is_empty()
}

fn machines<'a>(
    b: &mut Builder,
    report: &mut Report,
    data: &Dynamics,
    at: &'a Places,
) -> HashMap<Key, Written<'a>> {
    let mut written: HashMap<Key, Written> = HashMap::new();
    let mut lost = Vec::new();
    let (mut stiff, mut step_up) = (0, 0);
    for record in &data.records {
        if machine_model(&record.model).is_none() {
            continue;
        }
        let key = (record.bus, record.id.clone());
        let place = at.machines.get(&key);
        let ready = machine_values(record).zip(place);
        let Some(((names, values), place)) = ready.filter(|_| !written.contains_key(&key)) else {
            lost.push(kept(record).at(place.map(|m| &m.id)));
            continue;
        };
        let of = |name: &str| names.iter().position(|n| *n == name).map(|i| values[i]);
        let classical = record.model == "GENCLS";
        let class = if classical {
            "SynchronousMachineSimplified"
        } else {
            "SynchronousMachineTimeConstantReactance"
        };
        let id = b.add(class, &format!("{}:dynamics", place.key), &place.name);
        b.link(
            &id,
            "SynchronousMachineDynamics.SynchronousMachine",
            &place.id,
        );
        b.flag(&id, "DynamicsFunctionBlock.enabled", true);
        // From per unit of MBASE to per unit of the rating.
        let up = place.rated / place.mbase;
        let mut h = of("H").unwrap_or(0.0) / up;
        if classical && h == 0.0 {
            h = STIFF;
            stiff += 1;
        }
        b.num(&id, "RotatingMachineDynamics.inertia", h);
        let d = of("D").unwrap_or(0.0) / up;
        b.num(&id, "RotatingMachineDynamics.damping", d);
        // PSS/E's own where the file has none.
        let [r, x] = place.source.unwrap_or([0.0, 1.0]);
        let [rt, xt] = place.step_up;
        step_up += usize::from(place.step_up != [0.0; 2]);
        b.num(
            &id,
            "RotatingMachineDynamics.statorResistance",
            (r + rt) * up,
        );
        let leakage = of("XL").unwrap_or(x);
        let attr = "RotatingMachineDynamics.statorLeakageReactance";
        b.num(&id, attr, (leakage + xt) * up);
        if !classical {
            detailed(b, &id, &of, |x| (x + xt) * up);
        }
        let machine = Written {
            id,
            at: place,
            detailed: !classical,
        };
        written.insert(key, machine);
    }
    report.lose(
        lost,
        "machine model(s) of the dynamic data without their machine, of another number of \
         parameters, or a second of a machine",
    );
    report.note(
        stiff,
        "classical machine model(s) without inertia, PSS/E's infinite bus: written with an \
         inertia constant of 1000000 s",
    );
    report.note(
        step_up,
        "machine model(s) with a step-up transformer of their own (XTRAN), whose impedance is \
         added to the machine's: an exciter then holds the voltage of the bus",
    );
    written
}

/// What a machine with a field has besides: `of` gives PSS/E's parameters, and
/// `ohmic` a reactance as it is written.
fn detailed(
    b: &mut Builder,
    id: &str,
    of: &dyn Fn(&str) -> Option<f64>,
    ohmic: impl Fn(f64) -> f64,
) {
    const CLASS: &str = "SynchronousMachineTimeConstantReactance";
    let round = of("TQ10").is_some();
    let rotor = if round { "roundRotor" } else { "salientPole" };
    b.value(
        id,
        &format!("{CLASS}.rotorType"),
        &format!("RotorKind.{rotor}"),
    );
    let kind = "SynchronousMachineModelKind.subtransient";
    b.value(id, &format!("{CLASS}.modelType"), kind);
    let times = [
        ("tpdo", "TD10"),
        ("tppdo", "TD20"),
        ("tpqo", "TQ10"),
        ("tppqo", "TQ20"),
    ];
    for (attr, name) in times {
        if let Some(t) = of(name) {
            b.num(id, &format!("{CLASS}.{attr}"), t);
        }
    }
    // PSS/E's machines have no subtransient saliency.
    let reactances = [
        ("xDirectSync", "XD"),
        ("xDirectTrans", "XD1"),
        ("xDirectSubtrans", "XD2"),
        ("xQuadSync", "XQ"),
        ("xQuadTrans", "XQ1"),
        ("xQuadSubtrans", "XD2"),
    ];
    for (attr, name) in reactances {
        if let Some(x) = of(name) {
            b.num(id, &format!("{CLASS}.{attr}"), ohmic(x));
        }
    }
    b.num(id, &format!("{CLASS}.tc"), 0.0);
    b.num(id, &format!("{CLASS}.ks"), 0.0);
    b.num(id, "SynchronousMachineDetailed.efdBaseRatio", 1.0);
    let base = "SynchronousMachineDetailed.ifdBaseType";
    b.value(id, base, "IfdBaseKind.ifag");

    let get = |name: &str| of(name).unwrap_or(0.0);
    let factors = [get("S10"), get("S12")];
    b.num(id, "RotatingMachineDynamics.saturationFactor", factors[0]);
    b.num(
        id,
        "RotatingMachineDynamics.saturationFactor120",
        factors[1],
    );
    if round {
        let attr = "SynchronousMachineDetailed.saturationFactorQAxis";
        b.num(id, attr, factors[0]);
        let attr = "SynchronousMachineDetailed.saturationFactor120QAxis";
        b.num(id, attr, factors[1]);
    }
}

/// A control's parameters, resolved.
#[derive(Default)]
struct Values {
    numbers: Vec<(&'static str, f64)>,
    flags: Vec<(&'static str, bool)>,
    kinds: Vec<(&'static str, String)>,
    /// The terminals of buses it takes a signal from, and which.
    remote: Vec<(String, &'static str)>,
    /// The time constant of the measured voltage.
    measured: f64,
    /// The MW its power is per unit of.
    base: f64,
}

/// `record`'s parameters by where they go; `None` if there are not as many as
/// `control` has, or one has a value that the class cannot say.
fn control_values(
    control: &Control,
    record: &Record,
    machine: &MachineAt,
    places: &Places,
) -> Option<Values> {
    let numbers = numbers(record).filter(|v| v.len() == control.parameters.len())?;
    let mut out = Values {
        base: machine.mbase,
        ..Values::default()
    };
    let mut signal = 0;
    for ((_, to), &value) in control.parameters.iter().zip(&numbers) {
        let code = value as i64;
        match *to {
            Num(attr) => out.numbers.push((attr, value)),
            Flag(attr, no) => {
                (code == 1 || code == no).then_some(())?;
                out.flags.push((attr, code == 1));
            }
            Kind(attr, kinds) => {
                let (_, kind) = kinds.iter().find(|(c, _)| *c == code)?;
                out.kinds.push((attr, kind.to_string()));
            }
            Signal(attr) => {
                signal = code;
                let kind = match SIGNALS.get(usize::try_from(code).ok()?.wrapping_sub(1)) {
                    Some((kind, _)) => format!("InputSignalKind.{kind}"),
                    // A second input that is not used. The class asks for one all the
                    // same, and another than the first: its gain is 0 below.
                    None if code == 0 => {
                        let first = &out.kinds.last()?.1;
                        let mut kinds = SIGNALS.iter().map(|(k, _)| format!("InputSignalKind.{k}"));
                        kinds.find(|kind| kind != first)?
                    }
                    None => return None,
                };
                out.kinds.push((attr, kind));
            }
            Bus => {
                let kind = usize::try_from(signal - 1).ok().and_then(|i| SIGNALS[i].1);
                if code != 0
                    && let Some(kind) = kind
                {
                    let bus = u64::try_from(code).ok()?;
                    if bus != record.bus {
                        out.remote.push((places.buses.get(&bus)?.clone(), kind));
                    }
                }
            }
            Measured => out.measured = value,
            Rating if value > 0.0 => out.base = value,
            Zero if value != 0.0 => return None,
            Given(_) if value == 0.0 => return None,
            Given(attr) => out.numbers.push((attr, value)),
            Rating | Zero | Unused => {}
        }
    }
    let mut set = |attr: &str, to: &dyn Fn(f64) -> f64| {
        for (_, v) in out.numbers.iter_mut().filter(|(a, _)| *a == attr) {
            *v = to(*v);
        }
    };
    // 0 is no cutoff in PSS/E. In IEC 61970-302 the output is 0 at any voltage
    // above it, and the class has to have one.
    set("vcu", &|v| if v == 0.0 { NEVER } else { v });
    if record.model == "ST2CUT" && numbers[2] == 0.0 {
        set("k2", &|_| 0.0);
    }
    // Power is per unit of MBASE in PSS/E, and of the rating in CGMES.
    let up = machine.rated / machine.mbase;
    match (record.model.as_str(), numbers[0]) {
        ("IEEEST", 3.0 | 4.0) => set("ks", &|k| k * up),
        ("ST2CUT", 3.0 | 4.0) => set("k1", &|k| k * up),
        // Of the same power, whose washout of it comes first.
        ("STAB2A", _) => set("k2", &|k| k * up),
        _ => {}
    }
    if record.model == "ST2CUT" && matches!(numbers[2], 3.0 | 4.0) {
        set("k2", &|k| k * up);
    }
    if record.model == "IEEEST" {
        // KS s T5 / (1 + s T6) here, and s T5 / (1 + s T5) times 1 / (1 + s T6)
        // there: the same with T6 for its T5, and the rest in the gain.
        let [t5, t6] = [numbers[12], numbers[13]];
        (t6 > 0.0).then_some(())?;
        set("ks", &|k| k * t5 / t6);
        set("t5", &|_| t6);
        set("t6", &|_| 0.0);
    }
    Some(out)
}

/// Writes a control of a machine that is `on` its model's object, or on its
/// exciter's, and gives its own.
fn write_control(
    b: &mut Builder,
    control: &Control,
    values: &Values,
    (machine, on): (&MachineAt, &str),
    kind: &str,
) -> String {
    let class = control.class;
    let key = format!("{}:{kind}", machine.key);
    let id = b.add(class, &key, &machine.name);
    b.flag(&id, "DynamicsFunctionBlock.enabled", true);
    let link = match control.role {
        Role::Exciter => "ExcitationSystemDynamics.SynchronousMachineDynamics",
        Role::Governor => "TurbineGovernorDynamics.SynchronousMachineDynamics",
        Role::Stabilizer => "PowerSystemStabilizerDynamics.ExcitationSystemDynamics",
    };
    b.link(&id, link, on);
    if control.role == Role::Governor {
        b.num(&id, &format!("{class}.mwbase"), values.base);
    }
    let mut numbers = values.numbers.clone();
    // Without saturation the voltages it is given at are often 0, where the class
    // asks for more, and mean nothing.
    for [(e1, s1), (e2, s2)] in [
        [("ve1", "seve1"), ("ve2", "seve2")],
        [("efd1", "seefd1"), ("efd2", "seefd2")],
    ] {
        let of = |name: &str| numbers.iter().find(|(a, _)| *a == name).map(|(_, v)| *v);
        if of(s1) == Some(0.0) && of(s2) == Some(0.0) {
            for (attr, v) in &mut numbers {
                if *v == 0.0 && (*attr == e1 || *attr == e2) {
                    *v = if *attr == e1 { 1.0 } else { 2.0 };
                }
            }
        }
    }
    for (attr, value) in &numbers {
        b.num(&id, &format!("{class}.{attr}"), *value);
    }
    for (attr, value) in &values.flags {
        b.flag(&id, &format!("{class}.{attr}"), *value);
    }
    for (attr, value) in &values.kinds {
        b.value(&id, &format!("{class}.{attr}"), value);
    }
    for (attr, value) in control.besides {
        let attr = format!("{class}.{attr}");
        if let Some(other) = value.strip_prefix('=') {
            let same = numbers.iter().find(|(a, _)| *a == other);
            b.num(&id, &attr, same.map_or(0.0, |(_, v)| *v));
        } else if value.contains('.') {
            b.value(&id, &attr, value);
        } else {
            b.text(&id, &attr, value);
        }
    }
    if values.measured > 0.0 {
        let of = b.add(
            "VCompIEEEType1",
            &format!("{key}:compensator"),
            &machine.name,
        );
        b.flag(&of, "DynamicsFunctionBlock.enabled", true);
        b.link(
            &of,
            "VoltageCompensatorDynamics.ExcitationSystemDynamics",
            &id,
        );
        for (name, value) in named(["rc", "xc", "tr"], [0.0, 0.0, values.measured]) {
            if let Value::Number(value) = value {
                b.num(&of, &format!("VCompIEEEType1.{name}"), value);
            }
        }
    }
    for (i, (terminal, signal)) in values.remote.iter().enumerate() {
        let of = b.add(
            "RemoteInputSignal",
            &format!("{key}:signal:{i}"),
            &machine.name,
        );
        b.link(&of, "RemoteInputSignal.PowerSystemStabilizerDynamics", &id);
        b.link(&of, "RemoteInputSignal.Terminal", terminal);
        let kind = format!("RemoteSignalKind.{signal}");
        b.value(&of, "RemoteInputSignal.remoteSignalType", &kind);
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_end_at_their_mark() {
        let text = "/ a comment\n  1 'GENCLS' '1 ' 4.0,\n 0.5D0 / 2,'SEXS',1,,2 /\n\
                    3 'USRMDL' 1 'A/B' 7";
        let records = parse(text.as_bytes()).unwrap().records;
        let of = |k: usize| {
            (
                records[k].bus,
                records[k].model.as_str(),
                records[k].id.as_str(),
            )
        };
        assert_eq!((of(0), of(1)), ((1, "GENCLS", "1"), (2, "SEXS", "1")));
        assert_eq!(numbers(&records[0]), Some(vec![4.0, 0.5]));
        assert_eq!(records[1].parameters, ["", "2"]);
        assert_eq!(records[2].parameters, ["A/B", "7"]);
        let more = parse(b"Line 'Toggle' L1 1.0 /\n1 'GENCLS' 1 4 0 /").unwrap();
        assert_eq!((more.records.len(), more.others[0].0), (1, 1));
        for none in ["", "/ nothing\n", "bus 'X' 1 /", "1 'X' /"] {
            assert!(parse(none.as_bytes()).is_err(), "{none}");
        }
    }
}
