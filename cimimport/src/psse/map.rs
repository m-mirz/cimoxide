//! PSS/E power flow data as a CGMES model: EQ, SSH, TP and SV, and SC where
//! machines have short-circuit data. What the files beside it add is in
//! [`super::sequence`] and [`super::dynamics`].
//!
//! What a power flow of the converted model gives is meant to be what PSS/E
//! stored in the file:
//!
//! - **Buses** are built as MATPOWER's are ([`crate::matpower::map`]): a busbar,
//!   a node and a topological node each, 1 kV where there is no base voltage.
//!   Buses of type 4 are kept with everything on them disconnected.
//! - **Substations**: version 35's own, joined further where a transformer or
//!   a switch connects two; buses without one are grouped by transformer and
//!   switch, and by name where a line joins them.
//! - **Transformers** come in units that `CW`, `CZ` and `CM` tell; all are
//!   first brought to per unit of the bus voltage and the system base. PSS/E
//!   has a ratio at each winding and the impedance between them, so each
//!   winding is an end rated at its ratio times the bus's base voltage. Of two
//!   windings, the one rated highest is end 1 and carries the impedance, as
//!   CGMES asks; the impedances between the pairs of three become a star. The
//!   magnetising admittance is at winding 1's bus in PSS/E, which CGMES cannot
//!   say of end 2: it is moved to end 1, by the square of the ratio.
//! - **Tap changers** are written where the file has control for a winding, or
//!   a range of its own that its tap is a step of. A tap between two steps
//!   moves the range by less than half a step, so that the ratio is the
//!   file's. CGMES holds the impedance in ohms at every step, so a tap that
//!   moves from there differs slightly from PSS/E's.
//! - **Loads** are the sum of their constant power, current and admittance
//!   parts at 1 pu, with the shares in a `LoadResponseCharacteristic`.
//! - **Switched shunts** have a section per step, the reactors' and the
//!   capacitors' in the order they switch. One whose present susceptance is no
//!   step is written as a fixed shunt of it: the stored voltages need it.
//! - **Machines** hold a voltage where their bus is of type 2 or 3, their own
//!   bus's or a remote one's. A limit of ±9999 MW or beyond is PSS/E's way to
//!   say none. Its source impedance (`ZSORCE`) is short-circuit data. The
//!   file does not say whether it is the subtransient one, which it is taken
//!   for. What the short-circuit profile requires for the negative and the zero
//!   sequence is in another file of PSS/E's (`.seq`, [`super::sequence`]). Without
//!   it that is left out: a value made up would give wrong currents. A machine's
//!   own step-up transformer (`XTRAN`) is part of the source impedance and noted:
//!   PSS/E's power flow has the machine's P, Q and voltage at the bus, and uses
//!   the transformer for faults and dynamics alone.
//! - **Distributed generation** in a load's record is an injection of its own.
//! - **Induction machines** draw the active power they are set to, and the
//!   reactive power that follows from their circuit ([`super::motor`]).
//! - **FACTS devices**: the shunt part is a `StaticVarCompensator` that holds a
//!   voltage. Its limit is a current in PSS/E and a reactance in CGMES, the two
//!   the same at 1 pu. CGMES has no series part.
//! - **Impedance correction tables** are the table of a tap changer: the
//!   impedance of each step, against that of the present one, which the end
//!   has. Without a tap changer the end has the corrected impedance.
//! - **DC lines** are converters and DC lines ([`super::dc`]).
//!
//! What has no place in CGMES or is not converted is noted, with its count.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::dc::{self, Ac, Told};
use super::dynamics::{self, Dynamics};
use super::motor;
use super::parse::{Case, Correction, PsseError, Transformer, Winding};
use super::sequence::{
    self, LineAt, MachineAt, Places, Sections, Sequence, ShuntAt, TransformerAt,
};
use crate::build::{Builder, Finished, Header};
use crate::grid::{
    self, End, Impedance, Layout, Machine, Point, STAR, Steps, SvState, UnionFind, branch_class,
    branch_end, branch_values, end_values, fixed_shift, islands, limit_type, linear_shunt,
    machine_values, percent, phase_changer, phase_table, positive, ratings, ratio_changer,
    shunt_sections, tap_table, terminal, transformer_end, voltage_control,
};
use crate::source::{Fields, Report, Value, named};
use crate::{Model, Options, SourceRecord};

/// The reactance, per unit, given to a transformer that has no impedance: no
/// solver takes none.
const LEAST_X: f64 = 1e-5;

/// Up to here, per unit, a branch marked as a switch is one: PSS/E's own
/// threshold, `THRSHZ`.
const ZERO_X: f64 = 1e-4;

/// From here on, in MW, a machine's limit is none.
const NO_LIMIT: f64 = 9999.0;

/// The substation a bus's name tells: without the number of its section or, as
/// PowerWorld cuts names to length, `~1`. `None` for a name that tells none,
/// such as `12` or `Bus 12`.
fn station(name: &str) -> Option<&str> {
    let name = match name.rsplit_once('~') {
        Some((stem, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => stem.trim(),
        _ => grid::station_name(name),
    };
    (name.chars().any(char::is_alphabetic) && !name.eq_ignore_ascii_case("bus")).then_some(name)
}

/// Complex numbers, as far as impedances need them.
type Z = [f64; 2];

/// A transformer's values, whatever units the file has them in.
#[derive(Debug, Clone, PartialEq)]
pub struct Normal {
    /// Each winding's ratio, per unit of its bus's base voltage.
    pub ratio: Vec<f64>,
    /// Of two windings, the impedance between them; of three, each winding's in
    /// the star. Per unit on the system base.
    pub z: Vec<Z>,
    /// The magnetising admittance at winding 1's bus, per unit on the system
    /// base.
    pub y: Z,
}

/// A voltage ratio, in the units of `cw`, per unit of the bus's `kv`.
fn ratio(cw: i64, value: f64, nominal_kv: f64, kv: f64) -> f64 {
    match cw {
        2 => value / kv,
        3 if nominal_kv > 0.0 => value * nominal_kv / kv,
        _ => value,
    }
}

/// `t` in one form, by its codes. `kv` has its buses' base voltages.
pub fn normalise(t: &Transformer, kv: &[f64], base_mva: f64) -> Normal {
    let ratios = t.windings.iter().zip(kv).map(|(w, &kv)| {
        // Not given, or 0: the nominal ratio.
        if w.ratio > 0.0 {
            ratio(t.cw, w.ratio, w.nominal_kv, kv)
        } else {
            1.0
        }
    });
    let pairs: Vec<Z> = t
        .impedance
        .iter()
        .map(|&[r, x, mva]| {
            let mva = if mva > 0.0 { mva } else { base_mva };
            match t.cz {
                1 => [r, x],
                2 => [r * base_mva / mva, x * base_mva / mva],
                // Load loss in watts, and the magnitude of the impedance.
                _ => {
                    let r = r / 1e6 / mva;
                    let x = (x * x - r * r).max(0.0).sqrt().copysign(x);
                    [r * base_mva / mva, x * base_mva / mva]
                }
            }
        })
        .collect();
    let z = match pairs[..] {
        [z12, z23, z31] => {
            let star = |a: Z, b: Z, c: Z| [0, 1].map(|i| (a[i] + b[i] - c[i]) / 2.0);
            vec![
                star(z12, z31, z23),
                star(z12, z23, z31),
                star(z23, z31, z12),
            ]
        }
        _ => pairs,
    };
    let y = if t.cm == 2 {
        // No-load loss in watts, and the exciting current per unit on the
        // windings' base, both at the nominal voltage of winding 1.
        let mva = Some(t.impedance[0][2])
            .filter(|&v| v > 0.0)
            .unwrap_or(base_mva);
        let nominal = Some(t.windings[0].nominal_kv)
            .filter(|&v| v > 0.0)
            .unwrap_or(kv[0]);
        let at_base = (kv[0] / nominal).powi(2) / base_mva;
        let g = t.mag[0] / 1e6;
        let y = t.mag[1] * mva;
        [g * at_base, -(y * y - g * g).max(0.0).sqrt() * at_base]
    } else {
        t.mag
    };
    Normal {
        ratio: ratios.collect(),
        z,
        y,
    }
}

/// The steps of a winding's ratio: where it is, how far a step moves it, and
/// the ratio at the neutral step, all per unit of the bus's voltage.
fn ratio_steps(cw: i64, w: &Winding, at: f64, kv: f64) -> Option<(Steps, f64, f64)> {
    let controls = w.control.abs();
    if !matches!(controls, 0 | 1 | 2 | 4) || w.positions < 2 {
        return None;
    }
    // Without control, PSS/E's default range tells nothing about the winding.
    if controls == 0 && w.range == [1.1, 0.9] && w.positions == 33 {
        return None;
    }
    let [high, low] = w.range.map(|v| ratio(cw, v, w.nominal_kv, kv));
    let step = (high - low) / (w.positions - 1) as f64;
    if !positive(step) || !positive(low) {
        return None;
    }
    let place = (at - low) / step;
    let k = place.round();
    let last = (w.positions - 1) as f64;
    let on_a_step = (place - k).abs() < 0.02 && (0.0..=last).contains(&k);
    if controls == 0 && !on_a_step {
        return None;
    }
    // The step nearest the nominal ratio is the neutral one, and numbered 0.
    let neutral = ((1.0 - low) / step).round().clamp(0.0, last);
    let steps = Steps {
        low: (k.min(0.0) - neutral) as i64,
        high: (k.max(last) - neutral) as i64,
        neutral: 0,
        at: (k - neutral) as i64,
    };
    Some((steps, step, at - (k - neutral) * step))
}

/// The steps of a phase shifter's angle, and the degrees of one. The present
/// angle has to be a whole number of them from 0, which stretches or shrinks
/// them a little where the file's are not.
fn angle_steps(w: &Winding) -> Option<(Steps, f64)> {
    let [high, low] = w.range;
    if !matches!(w.control.abs(), 3 | 5) || w.positions < 2 || !positive(high - low) {
        return None;
    }
    let step = (high - low) / (w.positions - 1) as f64;
    let at = (w.angle / step).round();
    let (at, step) = if w.angle == 0.0 {
        (0.0, step)
    } else if at == 0.0 {
        (w.angle.signum(), w.angle.abs())
    } else {
        (at, w.angle / at)
    };
    let steps = Steps {
        low: (low / step).round().min(at).min(0.0) as i64,
        high: (high / step).round().max(at).max(0.0) as i64,
        neutral: 0,
        at: at as i64,
    };
    Some((steps, step))
}

/// The Mvar at each step of a switched shunt but the one of none at all, in the
/// order of their sum: first the reactors' last step, last the capacitors'.
fn shunt_steps(blocks: &[(i64, f64)]) -> Vec<f64> {
    let run = |sign: f64| {
        let mut sum = 0.0;
        blocks
            .iter()
            .filter(move |(_, b)| b * sign > 0.0)
            .flat_map(|&(n, b)| std::iter::repeat_n(b, n.clamp(0, 999) as usize))
            .map(|b| {
                sum += b;
                sum
            })
            .collect::<Vec<f64>>()
    };
    let (mut reactors, capacitors) = (run(-1.0), run(1.0));
    if capacitors.is_empty() {
        return reactors;
    }
    reactors.reverse();
    if !reactors.is_empty() {
        // Between the two kinds all are out, which is a step of its own.
        reactors.push(0.0);
    }
    reactors.extend(capacitors);
    reactors
}

/// What a table multiplies the impedance by at `at`, between its points in
/// proportion and beyond them as at the last.
fn factor(table: &Correction, at: f64) -> Z {
    let k = table.partition_point(|(t, _)| *t <= at);
    match (k.checked_sub(1).map(|k| table[k]), table.get(k)) {
        (Some((t0, a)), Some(&(t1, b))) => {
            let part = (at - t0) / (t1 - t0);
            [0, 1].map(|i| a[i] + part * (b[i] - a[i]))
        }
        (Some((_, f)), None) | (None, Some(&(_, f))) => f,
        (None, None) => [1.0, 0.0],
    }
}

/// Whether a winding's table is of its phase shift, not its ratio. PSS/E goes
/// by what the winding controls; without control the values tell, as no ratio
/// is negative or above 2.
fn of_angle(w: &Winding, table: &Correction) -> bool {
    match w.control.abs() {
        1 | 2 => false,
        3 | 5 => true,
        _ => table.iter().any(|(t, _)| !(0.0..=2.0).contains(t)),
    }
}

fn times(a: Z, b: Z) -> Z {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}

/// The points of a tap changer's table, `point` giving the ratio and the angle
/// of each step and the impedance there. The deviations are from `now`.
fn table_points(
    steps: Steps,
    now: Z,
    point: impl Fn(i64) -> (f64, f64, Z),
) -> impl Iterator<Item = Point> {
    (steps.low..=steps.high).map(move |step| {
        let (ratio, angle, z) = point(step);
        let [r, x] = [0, 1].map(|i| match now[i] {
            0.0 => 0.0,
            now => percent(z[i] / now),
        });
        Point {
            ratio,
            angle,
            change: [r, x, 0.0, 0.0],
        }
    })
}

/// Keys, each used once: PSS/E tells what is alike by an identifier, and a file
/// that gives one twice still converts.
#[derive(Default)]
struct Keys {
    seen: HashMap<String, usize>,
    twice: usize,
}

impl Keys {
    fn get(&mut self, key: String) -> String {
        let n = self.seen.entry(key.clone()).or_default();
        *n += 1;
        if *n == 1 {
            key
        } else {
            self.twice += 1;
            format!("{key}#{n}")
        }
    }
}

/// `text` under `name`.
fn text(name: &str, text: &str) -> (String, Value) {
    (name.to_string(), Value::Text(text.to_string()))
}

/// Those of `row` that `keep` accepts by their name.
fn only(row: &Fields, keep: impl Fn(&str) -> bool) -> Fields {
    row.iter().filter(|(name, _)| keep(name)).cloned().collect()
}

/// Whether a switched shunt's column `name` is of its blocks: `n1`, `b1`, `s1`.
fn of_block(name: &str) -> bool {
    let number = name.strip_prefix(['n', 'b', 's']);
    number.is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
}

/// A branch or a switch between two buses, resolved.
struct Link {
    from: usize,
    to: usize,
    out: bool,
    key: String,
    name: String,
    kind: LinkKind,
}

#[derive(Clone, Copy, PartialEq)]
enum LinkKind {
    /// A row of the branch data, a line or, between two base voltages, a
    /// transformer without a ratio.
    Line(usize),
    /// A switch, of this class, open or not in normal operation, and its row in
    /// the branch data if it is from there.
    Switch(&'static str, bool, Option<usize>),
}

/// A transformer's buses and which of its windings are out of service.
struct Wound {
    at: Vec<usize>,
    out: Vec<bool>,
    key: String,
    name: String,
}

pub fn convert(case: &Case, stem: &str, options: &Options) -> Result<Model, PsseError> {
    convert_with(case, (None, None), stem, options)
}

/// As [`convert`], with the sequence and the dynamic data of the case, if there
/// are any.
pub fn convert_with(
    case: &Case,
    (sequence, dynamics): (Option<&Sequence>, Option<&Dynamics>),
    stem: &str,
    options: &Options,
) -> Result<Model, PsseError> {
    let mut places = Places::default();
    let n = case.buses.len();
    let base_mva = case.base_mva;
    let mut report = Report::of("psse");
    (report.source.values).extend(named(["sbase", "rev"], [base_mva, case.version as f64]));
    let mut keys = Keys::default();

    // --- Buses ---
    let mut index: HashMap<u64, usize> = HashMap::with_capacity(n);
    for (i, b) in case.buses.iter().enumerate() {
        if index.insert(b.number, i).is_some() {
            return Err(PsseError::Unsupported(format!(
                "bus data define bus {} twice",
                b.number
            )));
        }
    }
    let find = |section: &'static str, bus: u64| {
        index
            .get(&bus)
            .copied()
            .ok_or(PsseError::UnknownBus { section, bus })
    };
    let numbers: Vec<u64> = case.buses.iter().map(|b| b.number).collect();
    let names: Vec<String> = case
        .buses
        .iter()
        .map(|b| {
            // Many a file has a voltage level or nothing for a name.
            if b.name.chars().any(char::is_alphabetic) {
                b.name.split_whitespace().collect::<Vec<_>>().join(" ")
            } else {
                format!("Bus {}", b.number)
            }
        })
        .collect();
    let kv: Vec<f64> = case
        .buses
        .iter()
        .map(|b| if b.base_kv > 0.0 { b.base_kv } else { 1.0 })
        .collect();
    report.note(
        case.buses.iter().filter(|b| !positive(b.base_kv)).count(),
        "bus(es) without a base voltage given 1 kV; their per-unit values are kept",
    );
    let isolated: Vec<bool> = case.buses.iter().map(|b| b.kind == 4).collect();
    report.note(
        isolated.iter().filter(|&&i| i).count(),
        "isolated bus(es) kept, with their equipment disconnected and their branches \
         switched out",
    );

    // --- Branches, switches and transformers: ends and status ---
    let mut links = Vec::new();
    let mut between: HashMap<(usize, usize), usize> = HashMap::new();
    let mut link_name = |from: usize, to: usize, id: &str, own: &str| {
        if !own.is_empty() {
            return own.to_string();
        }
        let k = between.entry((from.min(to), from.max(to))).or_default();
        *k += 1;
        let name = format!("{} - {}", names[from], names[to]);
        if *k > 1 {
            format!("{name} ({id})")
        } else {
            name
        }
    };
    let mut to_itself = Vec::new();
    for (row, br) in case.branches.iter().enumerate() {
        let (from, to) = (find("branch", br.from)?, find("branch", br.to)?);
        if from == to {
            let key = format!("{}-{} {}", br.from, br.to, br.id);
            let mut fields = named(
                ["ibus", "jbus", "rpu", "xpu", "bpu", "stat"],
                [
                    br.from as f64,
                    br.to as f64,
                    br.r,
                    br.x,
                    br.b,
                    f64::from(u8::from(br.on)),
                ],
            );
            fields.extend([text("ckt", &br.id), text("name", &br.name)]);
            fields.extend(named(["rate1", "rate2", "rate3"], br.rates));
            let [[gi, bi], [gj, bj]] = br.end_shunts;
            fields.extend(named(["gi", "bi", "gj", "bj"], [gi, bi, gj, bj]));
            to_itself.push(SourceRecord::new("acline", key, fields));
            continue;
        }
        // Before version 35 a switch was a branch next to no impedance, whose
        // identifier begins with @ for a breaker and * for a disconnector.
        let class = match br.id.chars().next() {
            Some('*') => "Disconnector",
            _ => "Breaker",
        };
        let marked = br.id.starts_with(['@', '*']) && br.r == 0.0 && br.x.abs() <= ZERO_X;
        let switch = (marked || (br.r == 0.0 && br.x == 0.0)) && kv[from] == kv[to];
        let out = !br.on || isolated[from] || isolated[to];
        links.push(Link {
            from,
            to,
            out,
            key: keys.get(format!("branch:{}-{}:{}", br.from, br.to, br.id)),
            name: link_name(from, to, &br.id, &br.name),
            kind: if switch {
                LinkKind::Switch(class, out, Some(row))
            } else {
                LinkKind::Line(row)
            },
        });
    }
    for sw in &case.switches {
        let section = "system switching device";
        let (from, to) = (find(section, sw.from)?, find(section, sw.to)?);
        if from == to {
            let key = format!("{}-{} {}", sw.from, sw.to, sw.id);
            let mut fields = named(
                ["ibus", "jbus", "stat", "nstat", "stype"],
                [
                    sw.from as f64,
                    sw.to as f64,
                    f64::from(u8::from(sw.closed)),
                    f64::from(u8::from(sw.normally_closed)),
                    sw.kind as f64,
                ],
            );
            fields.extend([text("ckt", &sw.id), text("name", &sw.name)]);
            to_itself.push(SourceRecord::new("sysswd", key, fields));
            continue;
        }
        if kv[from] != kv[to] {
            return Err(PsseError::Unsupported(format!(
                "a switching device joins bus {} of {} kV and bus {} of {} kV",
                sw.from, kv[from], sw.to, kv[to]
            )));
        }
        let class = if sw.kind == 3 {
            "Disconnector"
        } else {
            "Breaker"
        };
        links.push(Link {
            from,
            to,
            out: !sw.closed || isolated[from] || isolated[to],
            key: keys.get(format!("switch:{}-{}:{}", sw.from, sw.to, sw.id)),
            name: link_name(from, to, &sw.id, &sw.name),
            kind: LinkKind::Switch(class, !sw.normally_closed, None),
        });
    }
    let mut wound = Vec::with_capacity(case.transformers.len());
    for t in &case.transformers {
        let at = t
            .windings
            .iter()
            .map(|w| find("transformer", w.bus))
            .collect::<Result<Vec<_>, _>>()?;
        if at.iter().collect::<HashSet<_>>().len() < at.len() {
            return Err(PsseError::Unsupported(format!(
                "{}: a transformer with two windings at one bus",
                t.place
            )));
        }
        // Of three windings one may be out alone: 2 and 3 by their number, 1
        // by a 4.
        let out = (0..at.len())
            .map(|k| {
                let alone = at.len() == 3 && t.status == [4, 2, 3][k];
                t.status == 0 || alone || isolated[at[k]]
            })
            .collect::<Vec<_>>();
        // Two windings are in or out together.
        let out = if at.len() == 2 {
            vec![out[0] || out[1]; 2]
        } else {
            out
        };
        let buses: Vec<String> = at.iter().map(|&i| numbers[i].to_string()).collect();
        let name = if t.name.is_empty() {
            let of: Vec<&str> = at.iter().map(|&i| names[i].as_str()).collect();
            match t.id.as_str() {
                "1" => of.join(" - "),
                id => format!("{} ({id})", of.join(" - ")),
            }
        } else {
            t.name.clone()
        };
        wound.push(Wound {
            at,
            out,
            key: keys.get(format!("transformer:{}:{}", buses.join("-"), t.id)),
            name,
        });
    }
    report.lose(to_itself, "branch(es) from a bus to itself left out");

    // --- Substations ---
    let mut groups = UnionFind::new(n);
    let mut given: HashMap<usize, &str> = HashMap::new();
    for s in &case.substations {
        let at = s
            .buses
            .iter()
            .map(|&bus| find("substation", bus))
            .collect::<Result<Vec<_>, _>>()?;
        for pair in at.windows(2) {
            groups.union(pair[0], pair[1]);
        }
        if !s.name.is_empty() {
            given.extend(at.iter().map(|&i| (i, s.name.as_str())));
        }
    }
    for w in &wound {
        for pair in w.at.windows(2) {
            groups.union(pair[0], pair[1]);
        }
    }
    for l in &links {
        if matches!(l.kind, LinkKind::Switch(..)) || kv[l.from] != kv[l.to] {
            groups.union(l.from, l.to);
        }
    }
    if options.name_grouping {
        for l in &links {
            let stations = [l.from, l.to].map(|i| station(&names[i]));
            if stations[0].is_some() && stations[0] == stations[1] {
                groups.union(l.from, l.to);
            }
        }
    }
    let group: Vec<usize> = (0..n).map(|i| groups.find(i)).collect();
    let mut station_of: HashMap<usize, String> = HashMap::new();
    for (i, &root) in group.iter().enumerate() {
        if let Some(name) = given.get(&i) {
            station_of.entry(root).or_insert_with(|| name.to_string());
        }
    }
    let station_of = |i: usize| {
        station_of.get(&i).cloned().unwrap_or_else(|| {
            station(&names[i]).map_or_else(
                || format!("Substation {}", numbers[i]),
                |name| name.to_string(),
            )
        })
    };
    report.notes.push(format!(
        "{n} buses in {} substations, {}",
        (0..n).filter(|&i| group[i] == i).count(),
        match (case.substations.is_empty(), options.name_grouping) {
            (false, _) => "the file's own, joined where a transformer or a switch connects two",
            (true, true) => {
                "grouped by transformer and switch, and by name where a line joins buses"
            }
            (true, false) => "grouped by transformer and switch",
        }
    ));

    let mut b = Builder::new(stem);
    let buses: Vec<grid::Bus> = (0..n)
        .map(|i| {
            let bus = &case.buses[i];
            let limit = |v: Option<f64>| v.map(|v| v * kv[i]).filter(|v| *v > 0.0);
            grid::Bus {
                number: bus.number,
                name: names[i].clone(),
                description: format!("PSS/E bus {}", bus.number),
                kv: kv[i],
                area: bus.area,
                limits: (limit(bus.normal[0]), limit(bus.normal[1])),
            }
        })
        .collect();
    let area_names: HashMap<i64, &str> = case
        .areas
        .iter()
        .filter(|a| a.name.chars().any(char::is_alphabetic))
        .map(|a| (a.number, a.name.as_str()))
        .collect();
    let area_name = |area: i64| {
        area_names
            .get(&area)
            .map_or_else(|| format!("Area {area}"), |name| name.to_string())
    };
    let layout = Layout::build(&mut b, stem, &buses, &group, station_of, area_name);
    report.note(
        layout.own_limits.0,
        "voltage level(s) whose buses differ in their voltage limits: written as VoltageLimits \
         on the buses",
    );
    let node = |i: usize| [&layout.node[i], &layout.tnode[i]];
    report.lose(
        (0..n)
            .map(|i| (i, &case.buses[i]))
            .filter(|(_, b)| {
                (0..2).any(|k| b.emergency[k].is_some() && b.emergency[k] != b.normal[k])
            })
            .map(|(i, b)| {
                let given = ["evhi", "evlo"].into_iter().zip(b.emergency);
                let fields = given.filter_map(|(name, v)| Some((name.into(), Value::Number(v?))));
                SourceRecord::new("bus", b.number, fields.collect()).at(node(i))
            })
            .collect(),
        "bus(es) with emergency voltage limits that differ from the normal ones: not converted",
    );

    let mut sv = SvState::default();
    for (i, bus) in case.buses.iter().enumerate() {
        sv.voltage
            .push((layout.tnode[i].clone(), bus.vm * kv[i], bus.va));
    }

    // --- Lines and switches ---
    let patl = limit_type(&mut b, "PATL", None);
    let rates = || {
        let lines = case.branches.iter().map(|b| b.rates);
        let windings = case.transformers.iter().flat_map(|t| &t.windings);
        lines.chain(windings.map(|w| w.rates))
    };
    let second = rates().any(|r| r[1] > r[0].max(0.0));
    let third = rates().any(|r| r[2] > r[0].max(r[1]).max(0.0));
    let tatl_b = second.then(|| limit_type(&mut b, "TATL 900", Some(900.0)));
    let tatl_c = third.then(|| limit_type(&mut b, "TATL 300", Some(300.0)));
    let kinds = |r: &[f64; 3]| {
        [
            (r[0], Some(&patl), "PATL"),
            (r[1], tatl_b.as_ref(), "TATL 900"),
            (r[2], tatl_c.as_ref(), "TATL 300"),
        ]
    };

    // An end of a branch at a bus, behind its breaker where they are wanted.
    let attach = |b: &mut Builder,
                  sv: &mut SvState,
                  eq: &str,
                  (key, name): (&str, &str),
                  (bus, side, seq): (usize, usize, usize),
                  out: bool| {
        let (cn, tn) = if options.breakers {
            let label = numbers[bus].to_string();
            let end = End {
                key,
                name,
                bus: &label,
                side,
                out,
                node: &layout.node[bus],
                tnode: &layout.tnode[bus],
                vl: layout.vl(bus),
                bv: layout.bv(bus),
            };
            branch_end(b, &end, sv)
        } else {
            (layout.node[bus].clone(), layout.tnode[bus].clone())
        };
        terminal(b, eq, key, seq, &cn, &tn, options.breakers || !out)
    };
    let shunt_at = |b: &mut Builder,
                    sv: &mut SvState,
                    (key, name): (&str, &str),
                    bus: usize,
                    // Per unit on the system base.
                    [g, susceptance]: [f64; 2],
                    on: bool| {
        let to_siemens = base_mva / (kv[bus] * kv[bus]);
        let id = linear_shunt(
            b,
            key,
            name,
            layout.vl(bus),
            kv[bus],
            (g * to_siemens, susceptance * to_siemens),
            1,
            1,
        );
        let (cn, tn) = (&layout.node[bus], &layout.tnode[bus]);
        let t = terminal(b, &id, key, 1, cn, tn, on);
        let v2 = if on { case.buses[bus].vm.powi(2) } else { 0.0 };
        sv.status.push((id.clone(), on));
        sv.sections.push((id, 1));
        sv.flow
            .push((t, g * base_mva * v2, -susceptance * base_mva * v2));
    };

    // What joins two buses and where: for the areas' tie flows.
    let mut ties: Vec<[(usize, String); 2]> = Vec::new();
    // The owners' shares of whatever has several.
    let mut shares: Vec<SourceRecord> = Vec::new();
    let mut inside: BTreeMap<usize, usize> = BTreeMap::new();
    let (mut switches, mut compensators, mut equivalents) = (0, 0, 0);
    let (mut uneven, mut no_ratio, mut charged) = (0, 0, 0);
    for l in &links {
        let of = (l.key.as_str(), l.name.as_str());
        let row = match l.kind {
            LinkKind::Line(row) | LinkKind::Switch(_, _, Some(row)) => Some(&case.branches[row]),
            LinkKind::Switch(..) => None,
        };
        if let Some(row) = row.filter(|r| !r.owners.is_empty()) {
            let key = format!("{}-{} {}", row.from, row.to, row.id);
            let record = SourceRecord::new("acline", key, row.owners.clone());
            shares.push(record.at([b.id(&l.key)]));
        }
        let description = row.map(|r| format!("PSS/E branch {}-{} {}", r.from, r.to, r.id));
        // The shunts at the ends, which a line can only hold if they are equal.
        let mut at_ends = row.map_or([[0.0; 2]; 2], |r| r.end_shunts);
        let mut on_line = [0.0, row.map_or(0.0, |r| r.b)];
        let terminals = if let LinkKind::Switch(class, normally_open, _) = l.kind {
            switches += 1;
            // A switch has no charging: that goes to its ends, too.
            for end in &mut at_ends {
                end[1] += on_line[1] / 2.0;
            }
            let id = b.add(class, &l.key, &l.name);
            if let Some(d) = &description {
                b.text(&id, "IdentifiedObject.description", d);
            }
            b.link(&id, "Equipment.EquipmentContainer", layout.vl(l.from));
            b.flag(&id, "Equipment.inService", true);
            b.flag(&id, "Switch.normalOpen", normally_open);
            b.flag(&id, "Switch.open", l.out);
            b.flag(&id, "Switch.locked", false);
            // Its buses are two in the file, and stay two topological nodes.
            b.flag(&id, "Switch.retained", true);
            sv.switches.push((id.clone(), l.out));
            [(l.from, 1), (l.to, 2)].map(|(bus, seq)| {
                let (cn, tn) = (&layout.node[bus], &layout.tnode[bus]);
                (bus, terminal(&mut b, &id, &l.key, seq, cn, tn, true))
            })
        } else {
            let row = row.expect("a line is a row of the branch data");
            if at_ends[0] == at_ends[1] {
                on_line = [2.0 * at_ends[0][0], on_line[1] + 2.0 * at_ends[0][1]];
                at_ends = [[0.0; 2]; 2];
            }
            let transformer = kv[l.from] != kv[l.to];
            let z_base = kv[l.from] * kv[l.from] / base_mva;
            let z = Impedance {
                r: row.r * z_base,
                x: row.x * z_base,
                g: on_line[0] / z_base,
                b: on_line[1] / z_base,
            };
            let class = if transformer {
                no_ratio += 1;
                charged += usize::from(z.b > 0.0);
                "PowerTransformer"
            } else {
                branch_class(&z)
            };
            compensators += usize::from(class == "SeriesCompensator");
            equivalents += usize::from(class == "EquivalentBranch");
            let eq = b.add(class, &l.key, &l.name);
            if let Some(d) = &description {
                b.text(&eq, "IdentifiedObject.description", d);
            }
            // A transformer's end 1 has the higher voltage.
            let turned = transformer && kv[l.to] > kv[l.from];
            let terminals = [(l.from, 1), (l.to, 2)].map(|(bus, side)| {
                let seq = if turned { 3 - side } else { side };
                (
                    bus,
                    attach(&mut b, &mut sv, &eq, of, (bus, side, seq), l.out),
                )
            });
            b.flag(&eq, "Equipment.inService", !l.out);
            sv.status.push((eq.clone(), !l.out));
            if transformer {
                b.link(
                    &eq,
                    "Equipment.EquipmentContainer",
                    layout.substation(l.from),
                );
                let order = if turned { [1, 0] } else { [0, 1] };
                for (n, k) in order.into_iter().enumerate() {
                    let (bus, t) = &terminals[k];
                    let bv = layout.bv(*bus);
                    let end = transformer_end(&mut b, of, &eq, n + 1, t, bv, kv[*bus], STAR);
                    let values = if n == 0 {
                        let z_base = kv[*bus] * kv[*bus] / base_mva;
                        Impedance {
                            r: row.r * z_base,
                            x: row.x * z_base,
                            g: on_line[0] / z_base,
                            b: on_line[1] / z_base,
                        }
                    } else {
                        Impedance::default()
                    };
                    end_values(&mut b, &end, &values);
                }
            } else {
                branch_values(
                    &mut b,
                    &eq,
                    of,
                    &z,
                    0.0,
                    layout.bv(l.from),
                    layout.area(l.from),
                );
                if group[l.from] == group[l.to] {
                    *inside.entry(group[l.from]).or_default() += 1;
                }
            }
            let at = LineAt {
                id: eq,
                class,
                from: numbers[l.from],
                terminals: terminals.each_ref().map(|(_, t)| t.clone()),
                kv: kv[l.from],
            };
            places.line(numbers[l.to], &row.id, at);
            terminals
        };
        if let Some(row) = row {
            for (k, (bus, t)) in terminals.iter().enumerate() {
                ratings(&mut b, of, k + 1, t, kv[*bus], kinds(&row.rates));
            }
        }
        if at_ends != [[0.0; 2]; 2] {
            uneven += 1;
            for (k, (bus, _)) in terminals.iter().enumerate() {
                if at_ends[k] != [0.0; 2] {
                    let key = format!("{}:shunt{}", l.key, k + 1);
                    let name = format!("{} shunt {}", l.name, numbers[*bus]);
                    shunt_at(&mut b, &mut sv, (&key, &name), *bus, at_ends[k], !l.out);
                }
            }
        }
        ties.push(terminals);
    }
    report.note(
        switches,
        "branch(es) without impedance, or switching device(s), written as retained switches",
    );
    report.note(
        compensators,
        "branch(es) with a negative reactance written as SeriesCompensators",
    );
    report.note(
        equivalents,
        "branch(es) with a negative resistance written as EquivalentBranches",
    );
    report.note(
        no_ratio,
        "branch(es) between two base voltages written as transformers of the nominal ratio",
    );
    report.note(
        charged,
        "of these with line charging, kept though CGMES expects a transformer's b to be inductive",
    );
    report.note(
        uneven,
        "branch(es) whose shunts at the two ends differ: written as shunts at the buses",
    );
    for (root, count) in &inside {
        report.note(
            *count,
            &format!("line(s) inside substation {}", station_of(*root)),
        );
    }

    // --- Transformers ---
    let (mut odd, mut none, mut corrected) = (0, 0, 0);
    let (mut lost_control, mut moved) = (Vec::new(), Vec::new());
    let mut without_table = Vec::new();
    for (t, w) in case.transformers.iter().zip(&wound) {
        let of = (w.key.as_str(), w.name.as_str());
        let row = {
            let buses: Vec<String> = w.at.iter().map(|&i| numbers[i].to_string()).collect();
            format!("{} {}", buses.join("-"), t.id)
        };
        let own = b.id(&w.key);
        // Columns of winding `k`, whose names end in its number.
        let of_winding = |k: usize, names: &[&str], values: &[f64]| {
            let fields = names.iter().zip(values);
            let fields = fields.map(|(name, v)| (format!("{name}{}", k + 1), Value::Number(*v)));
            SourceRecord::new("transformer", &row, fields.collect())
        };
        if !t.owners.is_empty() {
            shares.push(SourceRecord::new("transformer", &row, t.owners.clone()).at([&own]));
        }
        let bus_kv: Vec<f64> = w.at.iter().map(|&i| kv[i]).collect();
        let mut normal = normalise(t, &bus_kv, base_mva);
        for z in &mut normal.z {
            if *z == [0.0; 2] {
                none += 1;
                z[1] = LEAST_X;
            }
        }
        // Of two windings, the first's table corrects the impedance; of three,
        // each its own.
        let plain = normal.z.clone();
        let tables: Vec<Option<&Correction>> = (t.windings.iter().enumerate())
            .map(|(k, w)| {
                let table = (w.table != 0 && k < plain.len())
                    .then(|| case.corrections.get(&w.table))?
                    .filter(|table| !table.is_empty());
                match table {
                    Some(_) => corrected += 1,
                    None => {
                        let record = of_winding(k, &["tab"], &[w.table as f64]);
                        without_table.push(record.at([&own]));
                    }
                }
                table
            })
            .collect();
        for (k, table) in tables.iter().enumerate() {
            if let Some(table) = table {
                let w = &t.windings[k];
                let at = if of_angle(w, table) {
                    w.angle
                } else {
                    normal.ratio[k]
                };
                normal.z[k] = times(plain[k], factor(table, at));
            }
        }
        odd += usize::from(normal.z.iter().any(|z| z[0] < 0.0 || z[1] <= 0.0));

        let taps: Vec<_> = (t.windings.iter().zip(&normal.ratio).zip(&bus_kv))
            .map(|((w, &at), &kv)| ratio_steps(t.cw, w, at, kv))
            .collect();
        // What each winding is rated, and its voltage at the present tap.
        let rated: Vec<f64> = (0..w.at.len())
            .map(|k| taps[k].map_or(normal.ratio[k], |(_, _, neutral)| neutral) * bus_kv[k])
            .collect();
        let now: Vec<f64> = (0..w.at.len())
            .map(|k| normal.ratio[k] * bus_kv[k])
            .collect();
        // The ends in CGMES's order, the highest voltage first. Between equals
        // the last of two: a tap changer is then not on the end with the
        // impedance.
        let mut order: Vec<usize> = (0..w.at.len()).collect();
        if order.len() == 2 {
            order.reverse();
        }
        order.sort_by(|&a, &b| rated[b].total_cmp(&rated[a]));

        let eq = b.add("PowerTransformer", &w.key, &w.name);
        let buses: Vec<String> = w.at.iter().map(|&i| numbers[i].to_string()).collect();
        b.text(
            &eq,
            "IdentifiedObject.description",
            &format!("PSS/E transformer {} {}", buses.join("-"), t.id),
        );
        let on = w.out.iter().any(|out| !out);
        b.flag(&eq, "Equipment.inService", on);
        b.link(
            &eq,
            "Equipment.EquipmentContainer",
            layout.substation(w.at[0]),
        );
        sv.status.push((eq.clone(), on));

        let end_number = |k: usize| 1 + order.iter().position(|&o| o == k).expect("an end");
        let terminals: Vec<String> = (0..w.at.len())
            .map(|k| {
                let place = (w.at[k], k + 1, end_number(k));
                attach(&mut b, &mut sv, &eq, of, place, w.out[k])
            })
            .collect();

        // The magnetising admittance in siemens, at winding 1's bus.
        let to_siemens = base_mva / (bus_kv[0] * bus_kv[0]);
        let y = normal.y.map(|v| v * to_siemens);
        let mut ends = vec![(String::new(), 0, 0.0); order.len()];
        for (at, &k) in order.iter().enumerate() {
            let end = transformer_end(
                &mut b,
                of,
                &eq,
                at + 1,
                &terminals[k],
                layout.bv(w.at[k]),
                rated[k],
                STAR,
            );
            ends[k] = (end.clone(), at + 1, now[k]);
            let z_base = now[k] * now[k] / base_mva;
            let values = if order.len() == 3 {
                let y = if k == 0 { y } else { [0.0; 2] };
                Impedance {
                    r: normal.z[k][0] * z_base,
                    x: normal.z[k][1] * z_base,
                    g: y[0],
                    b: y[1],
                }
            } else if at == 0 {
                let across = if k == 0 {
                    1.0
                } else {
                    (now[0] / now[1]).powi(2)
                };
                Impedance {
                    r: normal.z[0][0] * z_base,
                    x: normal.z[0][1] * z_base,
                    g: y[0] * across,
                    b: y[1] * across,
                }
            } else {
                Impedance::default()
            };
            end_values(&mut b, &end, &values);

            let winding = &t.windings[k];
            // Keys of what belongs to winding 1 are the transformer's.
            let key = match k {
                0 => w.key.clone(),
                _ => format!("{}:winding{}", w.key, k + 1),
            };
            let of = (key.as_str(), w.name.as_str());
            let enabled = winding.control > 0;
            let control = tap_control(
                &mut b,
                of,
                winding,
                &terminals[k],
                |bus| index.get(&bus).copied(),
                |i| (layout.busbar_terminal[i].as_str(), kv[i]),
            );
            let mut changer = None;
            if let Some((steps, step, neutral)) = taps[k] {
                let percent = step / neutral * 100.0;
                let on_load = winding.control != 0;
                let controlled = enabled && matches!(control, Some((1 | 2, _)));
                let id = ratio_changer(
                    &mut b, of, &end, rated[k], steps, percent, on_load, controlled, &mut sv,
                );
                if let Some(table) = tables[k].filter(|table| !of_angle(winding, table)) {
                    let key = format!("{key}:tap table");
                    let points = table_points(steps, normal.z[k], |s| {
                        let ratio = neutral + s as f64 * step;
                        // The end with the impedance has it in ohms at its own
                        // voltage, which moves with the tap.
                        let ohms = match order[0] == k || order.len() == 3 {
                            true => (ratio / normal.ratio[k]).powi(2),
                            false => 1.0,
                        };
                        let z = times(plain[k], factor(table, ratio));
                        (ratio / neutral, 0.0, z.map(|v| v * ohms))
                    });
                    let table = tap_table(&mut b, (&key, &w.name), false, steps.low, points);
                    b.link(&id, "RatioTapChanger.RatioTapChangerTable", &table);
                }
                if matches!(control, Some((1 | 2, _))) {
                    changer = Some(id);
                }
            }
            if let Some((steps, step)) = angle_steps(winding) {
                let given = (winding.range[0] - winding.range[1]) / (winding.positions - 1) as f64;
                if (step - given).abs() > 1e-9 {
                    let [high, low] = winding.range;
                    let steps = [high, low, winding.positions as f64];
                    let record = of_winding(k, &["rma", "rmi", "ntp"], &steps);
                    moved.push(record.at([&own, &end]));
                }
                let controlled = enabled && control.is_some();
                let id = if let Some(table) = tables[k].filter(|table| of_angle(winding, table)) {
                    let key = format!("{key}:shift table");
                    let points = table_points(steps, normal.z[k], |s| {
                        let degrees = s as f64 * step;
                        (1.0, degrees, times(plain[k], factor(table, degrees)))
                    });
                    let owner = tap_table(&mut b, (&key, &w.name), true, steps.low, points);
                    let on_load = control.is_some();
                    phase_table(
                        &mut b, of, &end, rated[k], steps, &owner, on_load, controlled, &mut sv,
                    )
                } else {
                    phase_changer(
                        &mut b,
                        of,
                        &end,
                        rated[k],
                        values.x,
                        steps,
                        step,
                        control.is_some(),
                        controlled,
                        &mut sv,
                    )
                };
                changer = control.is_some().then_some(id);
            } else if winding.angle != 0.0 {
                let (steps, step) = fixed_shift(winding.angle);
                phase_changer(
                    &mut b, of, &end, rated[k], values.x, steps, step, false, false, &mut sv,
                );
            }
            match (&changer, &control) {
                (Some(changer), Some((_, control))) => {
                    b.link(changer, "TapChanger.TapChangerControl", control);
                }
                _ if winding.control != 0 => {
                    let ([high, low], [most, least]) = (winding.range, winding.band);
                    let record = of_winding(
                        k,
                        &["cod", "cont", "rma", "rmi", "vma", "vmi", "ntp"],
                        &[
                            winding.control as f64,
                            winding.controlled as f64,
                            high,
                            low,
                            most,
                            least,
                            winding.positions as f64,
                        ],
                    );
                    lost_control.push(record.at([&own, &end]));
                }
                _ => {}
            }
        }
        let at = TransformerAt {
            id: own.clone(),
            buses: w.at.iter().map(|&i| numbers[i]).collect(),
            ends,
            base: Some(t.impedance[0][2])
                .filter(|&v| v > 0.0)
                .unwrap_or(base_mva),
        };
        places.transformer(&t.id, at);
        for (k, terminal) in terminals.iter().enumerate() {
            // Two windings share the ratings of the first.
            let rates = &t.windings[if w.at.len() == 2 { 0 } else { k }].rates;
            ratings(&mut b, of, k + 1, terminal, bus_kv[k], kinds(rates));
        }
        if let [one, two] = &terminals[..] {
            ties.push([(w.at[0], one.clone()), (w.at[1], two.clone())]);
        }
    }
    report.note(
        none,
        "transformer winding(s) without impedance given a reactance of 0.00001 pu",
    );
    report.note(
        odd,
        "transformer(s) with a negative resistance or a reactance not above zero, in the star of \
         three windings or in the file itself, kept so",
    );
    report.note(
        corrected,
        "transformer winding(s) with an impedance correction table: the impedance is that of the \
         present tap, and the steps of a tap changer have their own",
    );
    report.lose(
        without_table,
        "transformer winding(s) naming an impedance correction table the file does not have: \
         the impedance is the uncorrected one",
    );
    report.lose(
        moved,
        "phase shifter(s) whose steps are fitted to the present angle",
    );
    report.lose(
        lost_control,
        "transformer winding(s) whose tap control is not converted: it is of a DC line, or \
         names no bus or range",
    );
    if second || third {
        report.notes.push(
            "the second and third ratings written as temporary limits of 15 and 5 minutes; the \
             file gives no durations"
                .into(),
        );
    }

    // --- Machines ---
    let swing: Vec<bool> = case.buses.iter().map(|b| b.kind == 3).collect();
    let mut at = Vec::with_capacity(case.machines.len());
    let mut machine_on = Vec::with_capacity(case.machines.len());
    for m in &case.machines {
        let i = find("generator", m.bus)?;
        at.push(i);
        machine_on.push(m.on && !isolated[i]);
    }
    let machine_keys: Vec<String> = (case.machines.iter())
        .map(|m| keys.get(format!("machine:{}:{}", m.bus, m.id)))
        .collect();
    let machine_ids: Vec<String> = machine_keys.iter().map(|key| b.id(key)).collect();
    let of_machine = |k: usize, fields| {
        let m = &case.machines[k];
        SourceRecord::new("generator", format!("{} {}", m.bus, m.id), fields).at([&machine_ids[k]])
    };
    // The bus each machine holds the voltage of, and the control doing it.
    let mut control: BTreeMap<usize, (String, f64)> = BTreeMap::new();
    let mut holds: Vec<Option<usize>> = vec![None; case.machines.len()];
    let (mut conflicts, mut remote) = (Vec::new(), 0);
    for (k, m) in case.machines.iter().enumerate() {
        if !matches!(case.buses[at[k]].kind, 2 | 3) {
            continue;
        }
        let of = match m.ireg {
            0 => at[k],
            bus => find("generator", bus)?,
        };
        holds[k] = Some(of);
        if !machine_on[k] {
            continue;
        }
        remote += usize::from(of != at[k]);
        if let Some((_, vs)) = control.get(&of) {
            if *vs != m.vs {
                conflicts.push(of_machine(k, named(["vs"], [m.vs])));
            }
            continue;
        }
        let id = voltage_control(
            &mut b,
            &format!("bus:{}:control", numbers[of]),
            &format!("{} voltage", names[of]),
            &layout.busbar_terminal[of],
            m.vs * kv[of],
        );
        control.insert(of, (id, m.vs));
    }
    report.note(remote, "machine(s) holding the voltage of another bus");
    report.lose(
        conflicts,
        "machine(s) hold a bus's voltage together with another of a different set point; the \
         first one's is used",
    );
    report.note(
        (0..n)
            .filter(|&i| matches!(case.buses[i].kind, 2 | 3))
            .filter(|&i| !at.iter().zip(&machine_on).any(|(&at, &on)| on && at == i))
            .count(),
        "generator or swing bus(es) without a machine in service hold no voltage",
    );
    let mut on_bus: HashMap<usize, usize> = HashMap::new();
    for &i in &at {
        *on_bus.entry(i).or_default() += 1;
    }
    let (mut unlimited, mut raised, mut step_up, mut short_circuit) =
        (0, Vec::new(), Vec::new(), 0);
    for (k, m) in case.machines.iter().enumerate() {
        let (i, on) = (at[k], machine_on[k]);
        let key = machine_keys[k].clone();
        if !m.owners.is_empty() {
            shares.push(of_machine(k, m.owners.clone()));
        }
        let name = format!("{} G{}", names[i], m.id);
        let mbase = if m.mbase > 0.0 { m.mbase } else { base_mva };
        unlimited += usize::from(m.pt >= NO_LIMIT || m.pb <= -NO_LIMIT);
        let pmax = if m.pt >= NO_LIMIT {
            mbase.max(m.pg)
        } else {
            m.pt
        };
        let pmin = if m.pb <= -NO_LIMIT {
            m.pg.min(0.0)
        } else {
            m.pb
        };
        let pmin = pmin.min(pmax);
        let class = if m.wmod != 0 {
            "WindGeneratingUnit"
        } else {
            "ThermalGeneratingUnit"
        };
        // The swing bus's machines take the whole imbalance.
        let reference = on && swing[i];

        let sm = b.add("SynchronousMachine", &key, &name);
        // At least the unit's maximum output, which CGMES checks against it.
        let rated = mbase.max(pmax);
        let mut description = format!("PSS/E machine {} {}", m.bus, m.id);
        if rated > mbase {
            raised.push(of_machine(k, named(["mbase"], [m.mbase])));
            // Dynamic data are per unit of this.
            description.push_str(&format!(", MBASE {mbase} MVA"));
        }
        b.text(&sm, "IdentifiedObject.description", &description);
        b.link(&sm, "Equipment.EquipmentContainer", layout.vl(i));
        let machine = Machine {
            unit: class,
            substation: layout.substation(i),
            in_service: m.on,
            p_range: [pmin, pmax],
            p: m.pg,
            q_range: [m.qb.min(m.qt), m.qt.max(m.qb)],
            q: m.qg,
            rated: [rated, kv[i]],
            reference,
        };
        machine_values(&mut b, &sm, (&key, &name), &machine);
        b.flag(&sm, "Equipment.inService", m.on);
        let held = holds[k].and_then(|of| control.get(&of));
        if let Some((rc, _)) = held {
            b.link(&sm, "RegulatingCondEq.RegulatingControl", rc);
            if (0.0..=100.0).contains(&m.rmpct) {
                b.num(&sm, "SynchronousMachine.qPercent", m.rmpct);
            }
        }
        b.flag(&sm, "RegulatingCondEq.controlEnabled", on && held.is_some());
        let (cn, tn) = (&layout.node[i], &layout.tnode[i]);
        let t = terminal(&mut b, &sm, &key, 1, cn, tn, on);
        sv.status.push((sm.clone(), on));
        let now = |v: f64| if on { v } else { 0.0 };
        sv.flow.push((t, now(-m.pg), now(-m.qg)));
        if m.xtran != [0.0; 2] {
            let [rt, xt] = m.xtran;
            step_up.push(of_machine(k, named(["rt", "xt", "gtap"], [rt, xt, m.gtap])));
        }
        let place = MachineAt {
            key: key.clone(),
            name: name.clone(),
            source: m.source,
            id: sm.clone(),
            kv: kv[i],
            mbase,
            rated,
            step_up: m.xtran,
        };
        places.machines.insert((m.bus, m.id.clone()), place);
        // The machine is at its bus, so what is between them is its own too.
        let source = (m.source.filter(|_| positive(mbase)))
            .map(|[r, x]| [r + m.xtran[0], x + m.xtran[1]])
            .filter(|[_, x]| positive(*x));
        if let Some([r, x]) = source {
            short_circuit += 1;
            // Per unit of the rating, and ohms at the bus's voltage.
            b.num(
                &sm,
                "SynchronousMachine.satDirectSubtransX",
                x * rated / mbase,
            );
            b.num(&sm, "SynchronousMachine.r", r * kv[i] * kv[i] / mbase);
        }
    }
    report.note(
        unlimited,
        "machine(s) with an active power limit of 9999 MW or beyond, which is none: 0 and MBASE \
         are used, or the output beyond them",
    );
    report.lose(
        raised,
        "machine(s) with an MBASE below their highest active power rated at that",
    );
    report.lose(
        step_up,
        "machine(s) with a step-up transformer of their own (XTRAN), which the power flow does \
         not have: only added to the source impedance, where there is one",
    );
    // Sequence data have the impedances themselves, for every machine.
    report.note(
        if sequence.is_some() { 0 } else { short_circuit },
        "machine(s) with a source impedance, written as the subtransient one: the file does not \
         say whether it is, and has no data of the negative and the zero sequence, which a \
         validation misses",
    );
    report.note(
        case.machines.iter().filter(|m| m.wmod == 0).count(),
        "machine(s) written as thermal: the file does not say what drives them",
    );

    // --- Loads ---
    let mut responses: HashMap<String, String> = HashMap::new();
    let (mut injections, mut following, mut lost_shares, mut generation) = (0, 0, Vec::new(), 0);
    for l in &case.loads {
        let i = find("load", l.bus)?;
        let on = l.on && !isolated[i];
        let key = keys.get(format!("load:{}:{}", l.bus, l.id));
        let name = format!("{} load {}", names[i], l.id);
        // The constant admittance's reactive part is a capacitor's.
        let parts = [
            [l.power[0], l.current[0], l.admittance[0]],
            [l.power[1], l.current[1], -l.admittance[1]],
        ];
        let [p, q] = parts.map(|part| part.iter().sum::<f64>());
        injections += usize::from(p < 0.0 || q < 0.0);
        let id = grid::load(&mut b, &key, &name, layout.vl(i), p, q);
        if parts.iter().any(|part| part[1] != 0.0 || part[2] != 0.0) {
            let shares = [(parts[0], p), (parts[1], q)].map(|(part, sum)| {
                if part == [0.0; 3] {
                    Some([1.0, 0.0, 0.0])
                } else {
                    (sum != 0.0).then(|| part.map(|v| v / sum))
                }
            });
            match shares {
                [Some(p), Some(q)] if b.ds.entries[&id].type_name() == "EnergyConsumer" => {
                    following += 1;
                    let text = format!("{p:?} {q:?}");
                    let response = responses.entry(text.clone()).or_insert_with(|| {
                        grid::load_response(&mut b, &format!("load response:{text}"), p, q)
                    });
                    b.link(&id, "EnergyConsumer.LoadResponse", response);
                }
                _ => {
                    let ([pl, ql], [ip, iq], [yp, yq]) = (l.power, l.current, l.admittance);
                    let names = ["pl", "ql", "ip", "iq", "yp", "yq"];
                    let fields = named(names, [pl, ql, ip, iq, yp, yq]);
                    let record = SourceRecord::new("load", format!("{} {}", l.bus, l.id), fields);
                    lost_shares.push(record.at([&id]));
                }
            }
        }
        let (cn, tn) = (&layout.node[i], &layout.tnode[i]);
        let t = terminal(&mut b, &id, &key, 1, cn, tn, on);
        sv.status.push((id, on));
        let vm = case.buses[i].vm;
        let [p, q] = parts.map(|[s, i, y]| if on { s + i * vm + y * vm * vm } else { 0.0 });
        sv.flow.push((t, p, q));
        if l.generation != [0.0; 2] {
            generation += 1;
            let on = on && l.generation_on;
            let key = format!("{key}:generation");
            let name = format!("{name} generation");
            let [p, q] = l.generation.map(|v| -v);
            let id = grid::load(&mut b, &key, &name, layout.vl(i), p, q);
            let t = terminal(&mut b, &id, &key, 1, cn, tn, on);
            sv.status.push((id, on));
            sv.flow.push(if on { (t, p, q) } else { (t, 0.0, 0.0) });
        }
    }
    report.note(
        generation,
        "load(s) with distributed generation, written as an injection beside the load",
    );
    report.note(
        injections,
        "load(s) with a negative P or Q written as EquivalentInjections, as CGMES has no negative \
         loads",
    );
    report.note(
        following,
        "load(s) with constant current or admittance parts: their P and Q are the sum at 1 pu, \
         with the shares in a LoadResponseCharacteristic. A power flow that takes loads as \
         constant differs from PSS/E's",
    );
    report.lose(
        lost_shares,
        "load(s) with constant current or admittance parts written as constant power: they are \
         negative or cancel out",
    );

    // --- Shunts ---
    for s in &case.fixed_shunts {
        let i = find("fixed shunt", s.bus)?;
        let key = keys.get(format!("shunt:{}:{}", s.bus, s.id));
        let name = format!("{} shunt {}", names[i], s.id);
        let y = [s.g / base_mva, s.b / base_mva];
        let on = s.on && !isolated[i];
        shunt_at(&mut b, &mut sv, (&key, &name), i, y, on);
        let place = ShuntAt {
            id: b.id(&key),
            kv: kv[i],
            sections: Sections::Alike(1),
        };
        places.fixed_shunts.insert((s.bus, s.id.clone()), place);
    }
    let (mut between_steps, mut other_control, mut any_order) =
        (Vec::new(), Vec::new(), Vec::new());
    for s in &case.switched_shunts {
        let i = find("switched shunt", s.bus)?;
        let on = s.on && !isolated[i];
        let key = keys.get(format!("switched shunt:{}:{}", s.bus, s.id));
        let name = format!("{} switched shunt {}", names[i], s.id);
        let own = b.id(&key);
        let row = |keep: &dyn Fn(&str) -> bool| {
            let row = format!("{} {}", s.bus, s.id);
            SourceRecord::new("swshunt", row, only(&s.row, keep)).at([&own])
        };
        let steps = shunt_steps(&s.blocks);
        let close = |a: f64| (a - s.initial).abs() <= 1e-3 * s.initial.abs().max(1.0);
        let siemens = |mvar: f64| mvar / (kv[i] * kv[i]);
        let count = steps.len() as i64;
        // Its sections now: 0 is none, or there is a step of that susceptance.
        let sections = match steps.iter().position(|&v| close(v)) {
            Some(k) => Some(k as i64 + 1),
            None if close(0.0) && !steps.is_empty() => Some(0),
            None => None,
        };
        let (mut points, spare) = (Vec::new(), sections.is_none());
        let (id, sections) = match sections {
            Some(sections) if equal_steps(&steps) => {
                let each = (0.0, siemens(steps[0]));
                let vl = layout.vl(i);
                let id = linear_shunt(&mut b, &key, &name, vl, kv[i], each, count, sections);
                (id, sections)
            }
            Some(sections) => {
                let id = b.add("NonlinearShuntCompensator", &key, &name);
                b.link(&id, "Equipment.EquipmentContainer", layout.vl(i));
                b.flag(&id, "Equipment.inService", true);
                shunt_sections(&mut b, &id, kv[i], count, sections);
                for (k, &mvar) in steps.iter().enumerate() {
                    let point = b.add(
                        "NonlinearShuntCompensatorPoint",
                        &format!("{key}:point{}", k + 1),
                        "",
                    );
                    b.link(
                        &point,
                        "NonlinearShuntCompensatorPoint.NonlinearShuntCompensator",
                        &id,
                    );
                    let number = "NonlinearShuntCompensatorPoint.sectionNumber";
                    b.int(&point, number, k as i64 + 1);
                    b.num(&point, "NonlinearShuntCompensatorPoint.b", siemens(mvar));
                    b.num(&point, "NonlinearShuntCompensatorPoint.g", 0.0);
                    points.push(point);
                }
                (id, sections)
            }
            None => {
                between_steps.push(row(&of_block));
                let each = (0.0, siemens(s.initial));
                let id = linear_shunt(&mut b, &key, &name, layout.vl(i), kv[i], each, 1, 1);
                (id, 1)
            }
        };
        // With both kinds the sections begin with the last reactor.
        let mixed = [1.0, -1.0].map(|sign| s.blocks.iter().any(|(_, b)| b * sign > 0.0));
        let sections_of = if spare || mixed == [true; 2] {
            Sections::Other
        } else if points.is_empty() {
            Sections::Alike(s.blocks.len())
        } else {
            let of = |&(n, b): &(i64, f64)| if b == 0.0 { 0 } else { n };
            Sections::Points(s.blocks.iter().map(of).collect(), points)
        };
        let place = ShuntAt {
            id: id.clone(),
            kv: kv[i],
            sections: sections_of,
        };
        places.switched_shunts.insert((s.bus, s.id.clone()), place);
        if s.any_order && s.blocks.len() > 1 {
            any_order.push(row(&|name| name == "adjm"));
        }
        if !matches!(s.mode, 0..=2) {
            let control = [
                "modsw", "vswhi", "vswlo", "swreg", "nreg", "rmpct", "rmidnt",
            ];
            other_control.push(row(&|name| control.contains(&name)));
        }
        if matches!(s.mode, 1 | 2) {
            let of = match s.controlled {
                0 => i,
                bus => find("switched shunt", bus)?,
            };
            let rc = b.add("RegulatingControl", &format!("{key}:control"), &name);
            let mode = "RegulatingControlModeKind.voltage";
            b.value(&rc, "RegulatingControl.mode", mode);
            let at = &layout.busbar_terminal[of];
            grid::band(
                &mut b,
                &rc,
                at,
                s.band.map(|v| v * kv[of]),
                "UnitMultiplier.k",
                s.mode == 1,
            );
            b.flag(&rc, "RegulatingControl.enabled", true);
            b.link(&id, "RegulatingCondEq.RegulatingControl", &rc);
        }
        let (cn, tn) = (&layout.node[i], &layout.tnode[i]);
        let t = terminal(&mut b, &id, &key, 1, cn, tn, on);
        sv.status.push((id.clone(), on));
        sv.sections.push((id, sections));
        let v2 = if on { case.buses[i].vm.powi(2) } else { 0.0 };
        sv.flow.push((t, 0.0, -s.initial * v2));
    }
    report.lose(
        between_steps,
        "switched shunt(s) whose present susceptance is none of their steps written as fixed \
         shunts of it, without the steps",
    );
    report.lose(
        any_order,
        "switched shunt(s) whose blocks switch in any combination (ADJM): written as switching \
         in order",
    );
    report.lose(
        other_control,
        "switched shunt(s) controlling something other than a voltage: the control is not \
         converted",
    );

    // --- FACTS devices ---
    let (mut series, mut unplaced) = (Vec::new(), Vec::new());
    let (mut unlike, mut compensators) = (Vec::new(), 0);
    // Those in service first: a control they share has their set point.
    let mut facts: Vec<_> = case.facts.iter().collect();
    facts.sort_by_key(|f| f.mode == 0);
    for f in facts {
        let record = |fields| SourceRecord::new("facts", &f.name, fields);
        let Some(&i) = index.get(&f.bus) else {
            unplaced.push(record(f.row.clone()));
            continue;
        };
        if !positive(f.shunt) {
            if f.to != 0 {
                series.push(record(f.row.clone()));
            }
            continue;
        }
        compensators += 1;
        let on = f.mode != 0 && !isolated[i];
        let key = keys.get(format!("FACTS:{}:{}", f.bus, f.name));
        if f.to != 0 {
            series.push(record(f.row.clone()).at([b.id(&key)]));
        }
        let name = format!("{} {}", names[i], f.name);
        // Another bus only if no machine is there to hold its voltage.
        let of = (index.get(&f.controlled).copied())
            .filter(|&of| matches!(case.buses[of].kind, 1 | 2))
            .unwrap_or(i);
        let id = b.add("StaticVarCompensator", &key, &name);
        b.link(&id, "Equipment.EquipmentContainer", layout.vl(i));
        b.flag(&id, "Equipment.inService", true);
        let ohm = kv[i] * kv[i] / f.shunt;
        b.num(&id, "StaticVarCompensator.capacitiveRating", ohm);
        b.num(&id, "StaticVarCompensator.inductiveRating", -ohm);
        b.num(&id, "StaticVarCompensator.slope", 0.0);
        b.num(&id, "StaticVarCompensator.q", 0.0);
        let (rc, vset) = control.entry(of).or_insert_with(|| {
            let id = voltage_control(
                &mut b,
                &format!("bus:{}:control", numbers[of]),
                &format!("{} voltage", names[of]),
                &layout.busbar_terminal[of],
                f.vset * kv[of],
            );
            (id, f.vset)
        });
        if on && *vset != f.vset {
            unlike.push(record(named(["vset"], [f.vset])).at([&id]));
        }
        b.link(&id, "RegulatingCondEq.RegulatingControl", rc);
        b.flag(&id, "RegulatingCondEq.controlEnabled", on);
        let (cn, tn) = (&layout.node[i], &layout.tnode[i]);
        let t = terminal(&mut b, &id, &key, 1, cn, tn, on);
        sv.status.push((id, on));
        sv.flow.push((t, 0.0, 0.0));
    }
    report.note(
        compensators,
        "FACTS device(s) with a shunt part written as StaticVarCompensators: the file does not \
         have their reactive power, and it is written as 0",
    );
    report.lose(
        unlike,
        "of these hold a voltage together with another device of a different set point, which is \
         used",
    );
    report.lose(
        series,
        "FACTS device(s) with a series part, which CGMES has no place for: not converted",
    );

    // --- Induction machines ---
    let (mut motors, mut unknown) = (Vec::new(), 0);
    for m in &case.induction {
        let Some(&i) = index.get(&m.bus) else {
            unplaced.push(SourceRecord::new(
                "indmach",
                format!("{} {}", m.bus, m.id),
                m.row.clone(),
            ));
            continue;
        };
        let on = m.on && !isolated[i];
        let key = keys.get(format!("induction machine:{}:{}", m.bus, m.id));
        let name = format!("{} induction machine {}", names[i], m.id);
        let rated = if positive(m.rated_kv) {
            m.rated_kv
        } else {
            kv[i]
        };
        let base = if positive(m.mbase) { m.mbase } else { base_mva };
        let drawn = motor::power(m, case.buses[i].vm * kv[i] / rated);
        unknown += usize::from(drawn.is_none());
        let [p, q] = drawn.unwrap_or([m.set, 0.0]);
        let id = b.add("AsynchronousMachine", &key, &name);
        let row = format!("{} {}", m.bus, m.id);
        motors.push(SourceRecord::new("indmach", row, m.row.clone()).at([&id]));
        b.link(&id, "Equipment.EquipmentContainer", layout.vl(i));
        b.flag(&id, "Equipment.inService", true);
        b.num(&id, "RotatingMachine.ratedU", rated);
        b.num(&id, "RotatingMachine.ratedS", base);
        if !m.apparent {
            let text = format!("PSS/E MBASE {base} is its mechanical power, MW");
            b.text(&id, "IdentifiedObject.description", &text);
        }
        b.num(&id, "RotatingMachine.p", p);
        b.num(&id, "RotatingMachine.q", q);
        let kind = if m.set < 0.0 { "generator" } else { "motor" };
        b.value(
            &id,
            "AsynchronousMachine.asynchronousMachineType",
            &format!("AsynchronousMachineKind.{kind}"),
        );
        b.flag(&id, "RegulatingCondEq.controlEnabled", false);
        let (cn, tn) = (&layout.node[i], &layout.tnode[i]);
        let t = terminal(&mut b, &id, &key, 1, cn, tn, on);
        sv.status.push((id, on));
        sv.flow.push(if on { (t, p, q) } else { (t, 0.0, 0.0) });
    }
    report.lose(
        motors,
        "induction machine(s) with their power at the stored voltage, computed from their \
         equivalent circuit without saturation, taken as per unit of MBASE, which is written as \
         their rated apparent power",
    );
    report.note(
        unknown,
        "of these without a circuit, or unable to give their set power: that is their P, and \
         their Q is unknown and written as 0",
    );
    report.lose(
        unplaced,
        "FACTS device(s) or induction machine(s) at no bus of the file left out",
    );

    // --- DC lines ---
    let mut ac = Ac {
        index: &index,
        layout: &layout,
        isolated: &isolated,
        kv: &kv,
        vm: case.buses.iter().map(|b| b.vm).collect(),
        va: case.buses.iter().map(|b| b.va).collect(),
        base_mva,
        base_voltages: (0..n)
            .map(|i| (grid::kv_text(kv[i]), layout.bv(i).to_string()))
            .collect(),
        behind: Vec::new(),
    };
    let mut told = Told::default();
    // The rows of each line left out.
    let mut left_out: Vec<&[SourceRecord]> = Vec::new();
    for d in &case.dc_lines {
        find("two-terminal DC", d.rectifier.bus)?;
        find("two-terminal DC", d.inverter.bus)?;
        let key = keys.get(format!("dc:{}", d.name));
        let before = told.left_out;
        dc::two_terminal(&mut b, &mut sv, &mut ac, key, d, &mut told);
        if told.left_out > before {
            left_out.push(&d.rows);
        }
    }
    for d in &case.vsc_lines {
        for c in &d.converters {
            find("VSC DC line", c.bus)?;
        }
        let key = keys.get(format!("vsc:{}", d.name));
        let before = told.left_out;
        dc::vsc(&mut b, &mut sv, &mut ac, key, d, &mut told);
        if told.left_out > before {
            left_out.push(&d.rows);
        }
    }
    for d in &case.multi_terminals {
        let key = keys.get(format!("multi-terminal:{}", d.name));
        let before = told.left_out;
        dc::multi_terminal(&mut b, &mut sv, &mut ac, key, d, &mut told);
        if told.left_out > before {
            left_out.push(&d.rows);
        }
    }
    let behind = ac.behind;
    report.note(
        told.lines,
        "DC line(s) with a state computed from their settings and the stored AC voltages: \
         the file has none",
    );
    report.note(
        told.off,
        "of these blocked or without a set point: written out of service",
    );
    report.note(
        told.without_q,
        "voltage source converter(s) holding an AC voltage: the file does not have their \
         reactive power, and the SV leaves their flow out",
    );
    report.note(
        told.factors,
        "voltage source converter(s) with a power factor: a positive one is read as feeding \
         reactive power into the AC network",
    );
    // A line has several rows, and is one line.
    report.note(
        told.left_out,
        "DC line(s) left out: no converter holds the DC voltage, one is at no bus of the file, \
         or one is between two DC buses",
    );
    (report.source.records).extend(left_out.into_iter().flatten().cloned());

    // --- Areas and their interchange ---
    let used: HashSet<i64> = case.buses.iter().map(|b| b.area).collect();
    let areas: Vec<_> = case
        .areas
        .iter()
        .filter(|a| used.contains(&a.number))
        .collect();
    if areas.len() > 1 {
        let mut ids: HashMap<i64, String> = HashMap::new();
        for a in &areas {
            let key = keys.get(format!("control area:{}", a.number));
            let id = b.add("ControlArea", &key, &area_name(a.number));
            b.value(&id, "ControlArea.type", "ControlAreaTypeKind.Interchange");
            // CGMES counts what flows in.
            b.num(&id, "ControlArea.netInterchange", -a.export);
            b.num(&id, "ControlArea.pTolerance", a.tolerance);
            // CGMES has each control area with an energy area.
            let energy = b.add("LoadArea", &format!("{key}:load"), &area_name(a.number));
            b.link(&id, "ControlArea.EnergyArea", &energy);
            ids.insert(a.number, id);
        }
        let area = |i: usize| case.buses[i].area;
        for [one, two] in &ties {
            if area(one.0) == area(two.0) {
                continue;
            }
            // Counted at the far end, where what goes in arrives.
            for (own, far) in [(one, two), (two, one)] {
                let Some(control_area) = ids.get(&area(own.0)) else {
                    continue;
                };
                let name = format!("{} at {}", area_name(area(own.0)), names[far.0]);
                let id = b.add("TieFlow", &format!("tie flow:{}", far.1), &name);
                b.link(&id, "TieFlow.ControlArea", control_area);
                b.link(&id, "TieFlow.Terminal", &far.1);
                b.flag(&id, "TieFlow.positiveFlowIn", true);
            }
        }
        report.note(
            wound
                .iter()
                .filter(|w| w.at.len() == 3 && w.at.iter().any(|&i| area(i) != area(w.at[0])))
                .count(),
            "three-winding transformer(s) between areas left out of their interchange",
        );
    }

    // --- Islands and their angle references ---
    let joins = links
        .iter()
        .filter(|l| !l.out)
        .map(|l| (l.from, l.to))
        .chain(wound.iter().flat_map(|w| {
            let on: Vec<usize> = (0..w.at.len())
                .filter(|&k| !w.out[k])
                .map(|k| w.at[k])
                .collect();
            on.windows(2).map(|p| (p[0], p[1])).collect::<Vec<_>>()
        }))
        .chain(
            (n..)
                .zip(&behind)
                .filter(|(_, b)| b.2)
                .map(|(i, b)| (b.1, i)),
        );
    // The buses behind the converters' transformers follow the file's. One that
    // is on is in the island of the bus before it, whose number does for it.
    let numbers: Vec<u64> = (numbers.iter().copied())
        .chain(behind.iter().map(|b| numbers[b.1]))
        .collect();
    let mut tnodes = layout.tnode.clone();
    tnodes.extend(behind.iter().map(|b| b.0.clone()));
    let isolated: Vec<bool> = (isolated.iter().copied())
        .chain(behind.iter().map(|b| !b.2))
        .collect();
    let mut references = swing.clone();
    references.resize(numbers.len(), false);
    let (extra, without) = islands(&mut b, &numbers, &tnodes, joins, &isolated, &references);
    report.note(
        extra,
        "swing bus(es) share an island with another; the island's angle reference is its first",
    );
    report.note(without, "island(s) without a swing bus: no angle reference");

    if case.buses.iter().all(|b| b.vm == 1.0 && b.va == 0.0) {
        report
            .notes
            .push("the SV is a flat start (every VM 1, every VA 0), not a solved state".into());
    }
    sv.write(&mut b);

    if let Some(sequence) = sequence {
        sequence::write(&mut b, &mut report, sequence, &places, base_mva);
    }
    let moves = dynamics.is_some_and(|dynamics| {
        (places.buses).extend(numbers.iter().copied().zip(layout.busbar_terminal.clone()));
        dynamics::write(&mut b, &mut report, dynamics, &places)
    });

    // --- What is left out ---
    let inside = case.substations.iter().flat_map(|s| &s.inside);
    report.lose(
        inside
            .map(|(bus, record)| match index.get(bus) {
                Some(&i) => record.clone().at(node(i)),
                None => record.clone(),
            })
            .collect(),
        "node(s) and switching device(s) inside substations not converted: each bus is one busbar",
    );
    report.lose(shares, "set(s) of owners' shares not converted");
    let places = case.substations.iter().filter_map(|s| {
        let fields = named(["lati", "long"], s.place?);
        let of = s.buses.first().map(|bus| layout.substation(index[bus]));
        Some(SourceRecord::new("sub", s.number, fields).at(of))
    });
    let places: Vec<SourceRecord> = places.collect();
    let (tables, others): (Vec<_>, Vec<_>) =
        (case.unread.iter()).partition(|(what, _)| what.starts_with("row(s) of tables"));
    for (what, rows) in others {
        report.lose(rows.clone(), &format!("{what} not converted"));
    }
    report.lose(places, "place(s) of substations not converted");
    for (what, rows) in tables {
        report.lose(rows.clone(), &format!("{what} not converted"));
    }
    report.note(
        keys.twice,
        "object(s) with the identifier of another at the same buses, told apart by their order",
    );

    let title = case.titles.iter().filter(|t| !t.is_empty());
    let title = title.map(String::as_str).collect::<Vec<_>>().join(" / ");
    let title = match title.as_str() {
        "" => title,
        _ => format!(" ({title})"),
    };
    let description = format!("Converted from the PSS/E file {stem}{title} by cimoxide-import");
    let header = Header::new("psse", description, options);
    let mut profiles: Vec<&'static str> = if short_circuit > 0 || sequence.is_some() {
        crate::build::SHORT_CIRCUIT.to_vec()
    } else {
        crate::build::PROFILES.to_vec()
    };
    if moves {
        profiles.push("DY");
    }
    let Finished { ds, models } = b.finish(&header, &profiles);
    Ok(Model {
        ds,
        stem: stem.to_string(),
        profiles,
        notes: report.notes,
        models,
        source: report.source,
    })
}

/// Whether each step adds as much as the first.
fn equal_steps(steps: &[f64]) -> bool {
    let mut last = 0.0;
    steps.iter().all(|&v| {
        let step = v - last;
        last = v;
        (step - steps[0]).abs() <= 1e-9 * steps[0].abs()
    })
}

/// The control of a winding's tap changer: what it controls (1 a voltage, 2
/// reactive and 3 active power) and its id. `own` is the winding's terminal,
/// `busbar` a bus's, with its base voltage.
fn tap_control<'a>(
    b: &mut Builder,
    (key, name): (&str, &str),
    w: &Winding,
    own: &'a str,
    find: impl Fn(u64) -> Option<usize>,
    busbar: impl Fn(usize) -> (&'a str, f64),
) -> Option<(i64, String)> {
    let kind = w.control.abs();
    let (mode, terminal, kv) = match kind {
        1 => {
            let (terminal, kv) = busbar(find(w.controlled)?);
            ("voltage", terminal, kv)
        }
        2 => ("reactivePower", own, 1.0),
        3 | 5 => ("activePower", own, 1.0),
        _ => return None,
    };
    // Without a range there is no tap changer to control.
    if !positive(w.range[0] - w.range[1]) || w.positions < 2 {
        return None;
    }
    let key = format!("{key}:control");
    let limits = w.band.map(|v| v * kv);
    let id = grid::tap_control(b, (&key, name), mode, terminal, limits, w.control > 0);
    Some((kind, id))
}
