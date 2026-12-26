//! PSS/E sequence data, the `.seq` file beside a `.raw`: what the machines,
//! lines, transformers and shunts are in the negative and the zero sequence, for
//! faults to ground. It names buses and identifiers of the `.raw` and means
//! nothing without it.
//!
//! - **Machines**: the positive sequence reactances take the place of the power
//!   flow data's `ZSORCE`. Where the negative sequence is not given it is the
//!   positive one. A machine is earthed unless its zero sequence reactance is
//!   [`OPEN`] per unit or more, which is how files say that it is not.
//! - **Transformers**: the connection code says where the zero sequence current
//!   can flow, and CGMES how the windings are connected, from which the same
//!   follows ([`connection`]). A code whose paths no connection has is kept as
//!   data. The impedances of three windings are those of the star.
//! - **Lines**: the shunt admittances at the two ends are a part of the line's if
//!   they are equal.
//! - **Mutual impedances**: CGMES has the coupled part of a line as distances in
//!   km, and the lines are of no known length, so that only the coupling of two
//!   whole lines is written in full.
//! - **Shunts**: the zero sequence susceptance of a step is that of its section.
//!
//! Loads and the fault contributions of inverters have no place in CGMES.

use std::collections::HashMap;

use super::parse::{self, PsseError, Record};
use crate::build::Builder;
use crate::source::{Fields, Report, SourceRecord};

/// A zero sequence reactance, per unit, from which on a machine is not earthed.
pub const OPEN: f64 = 99.0;

/// The impedance of a winding that is short to ground in the star, per unit. Not
/// 0, which reads as not given.
const SHORT: f64 = 1e-5;

const MACHINE: [&str; 13] = [
    "ibus", "machid", "zrpos", "zxppdv", "zxpdv", "zxsdv", "zrneg", "zxnegdv", "zr0", "zx0dv",
    "czg", "zrg", "zxg",
];
const LOAD: [&str; 7] = ["ibus", "loadid", "pneg", "qneg", "grdflg", "pzero", "qzero"];
const LINE: [&str; 12] = [
    "ibus", "jbus", "ckt", "rlinz", "xlinz", "bchz", "gi", "bi", "gj", "bj", "ipr", "sctyp",
];
const MUTUAL: [&str; 12] = [
    "ibus", "jbus", "ckt1", "kbus", "lbus", "ckt2", "rm", "xm", "bij1", "bij2", "bkl1", "bkl2",
];
const TWO_WINDINGS: [&str; 17] = [
    "ibus", "jbus", "kbus", "ckt", "cz0", "czg", "cc", "rg1", "xg1", "r01", "x01", "rg2", "xg2",
    "r02", "x02", "rnutrl", "xnutrl",
];
const THREE_WINDINGS: [&str; 21] = [
    "ibus", "jbus", "kbus", "ckt", "cz0", "czg", "cc", "rg1", "xg1", "r01", "x01", "rg2", "xg2",
    "r02", "x02", "rg3", "xg3", "r03", "x03", "rnutrl", "xnutrl",
];
const FIXED_SHUNT: [&str; 4] = ["ibus", "shntid", "gszero", "bszero"];

#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    pub bus: u64,
    pub id: String,
    /// The positive sequence resistance, and the subtransient, transient and
    /// synchronous reactance; per unit of the machine's base, as all of these.
    pub r: Option<f64>,
    pub x: [Option<f64>; 3],
    pub negative: [Option<f64>; 2],
    pub zero: [Option<f64>; 2],
    /// The impedance its star point is earthed through, and its units.
    pub earthing: [f64; 2],
    pub units: i64,
    pub row: Fields,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub from: u64,
    pub to: u64,
    pub id: String,
    /// Per unit on the system base, as the shunts at the two ends.
    pub r: f64,
    pub x: f64,
    pub b: f64,
    pub ends: [[f64; 2]; 2],
    pub row: Fields,
}

/// Two lines side by side. The impedance is positive for currents from each
/// one's first bus to its second.
#[derive(Debug, Clone, PartialEq)]
pub struct Mutual {
    pub lines: [(u64, u64, String); 2],
    pub z: [f64; 2],
    /// Where the coupled part of each line begins and ends, as a share of it.
    pub parts: [[f64; 2]; 2],
    pub row: Fields,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transformer {
    pub buses: Vec<u64>,
    pub id: String,
    /// The units of its impedances and of those to ground: 1 per unit on the
    /// system base, 2 on the windings'.
    pub units: [i64; 2],
    /// The connection code, if given.
    pub code: Option<i64>,
    /// Between two windings, or of each of three in the star.
    pub z: Vec<[f64; 2]>,
    /// From each winding's star point to ground, and from one they share.
    pub earthing: Vec<[f64; 2]>,
    pub common: [f64; 2],
    /// Of two windings, a second impedance, which few of the codes use.
    pub second: [f64; 2],
    pub row: Fields,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shunt {
    pub bus: u64,
    pub id: String,
    /// Of a fixed one its conductance and susceptance, of a switched one the
    /// susceptance of a step of each block, in MW and Mvar at 1 pu.
    pub values: Vec<f64>,
    pub row: Fields,
}

/// The records of a file, as written.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sequence {
    pub machines: Vec<Machine>,
    pub lines: Vec<Line>,
    pub mutuals: Vec<Mutual>,
    pub transformers: Vec<Transformer>,
    pub switched_shunts: Vec<Shunt>,
    pub fixed_shunts: Vec<Shunt>,
    /// What has no place in CGMES: what it is, and its rows.
    pub unread: Vec<(&'static str, Vec<SourceRecord>)>,
}

/// Reads the `.seq` file `bytes`. `version` is the `.raw` file's, for a file
/// that does not say its own.
pub fn parse(bytes: &[u8], version: i64) -> Result<Sequence, PsseError> {
    let (first, mut reader) = parse::sequence_lines(bytes)?;
    let not_seq = |why: &str| PsseError::NotSeq(why.to_string());
    let change = (first.maybe(0).ok().flatten())
        .ok_or_else(|| not_seq("its first record does not begin with a number"))?;
    if change != 0.0 {
        return Err(PsseError::Unsupported(
            "the sequence data change data that are already loaded (IC is not 0)".into(),
        ));
    }
    let version = match first.maybe(1).ok().flatten() {
        Some(v) => v as i64,
        None => version,
    };
    if ![32, 33, 35].contains(&version) {
        return Err(PsseError::Version(version.to_string()));
    }
    let new = version >= 35;
    if new {
        reader.section("system-wide");
    }
    let mut out = Sequence::default();
    for r in reader.section("sequence generator") {
        // Programs that extend the format put columns of their own between.
        r.at_most(MACHINE.len())?;
        out.machines.push(Machine {
            bus: r.own_bus(0)?,
            id: r.id(1),
            r: r.maybe(2)?,
            x: [r.maybe(3)?, r.maybe(4)?, r.maybe(5)?],
            negative: [r.maybe(6)?, r.maybe(7)?],
            zero: [r.maybe(8)?, r.maybe(9)?],
            units: r.int(10, 1)?,
            earthing: [r.num(11, 0.0)?, r.num(12, 0.0)?],
            row: r.named(&MACHINE),
        });
    }
    let mut unread = |what: &'static str, rows: Vec<SourceRecord>| {
        if !rows.is_empty() {
            out.unread.push((what, rows));
        }
    };
    let record = |table: &str, r: &Record, columns: &[&str]| {
        SourceRecord::new(
            table,
            format!("{} {}", r.text(0), r.id(1)),
            r.named(columns),
        )
    };
    let loads = reader.section("sequence load");
    let loads = loads.iter().map(|r| record("seqload", r, &LOAD)).collect();
    unread("load(s) with sequence data", loads);
    for r in reader.section("zero sequence line") {
        out.lines.push(Line {
            from: r.own_bus(0)?,
            to: r.own_bus(1)?,
            id: r.id(2),
            r: r.num(3, 0.0)?,
            x: r.num(4, 0.0)?,
            b: r.num(5, 0.0)?,
            ends: [
                [r.num(6, 0.0)?, r.num(7, 0.0)?],
                [r.num(8, 0.0)?, r.num(9, 0.0)?],
            ],
            row: r.named(&LINE),
        });
    }
    for r in reader.section("mutual impedance") {
        out.mutuals.push(Mutual {
            lines: [
                (r.own_bus(0)?, r.own_bus(1)?, r.id(2)),
                (r.own_bus(3)?, r.own_bus(4)?, r.id(5)),
            ],
            z: [r.num(6, 0.0)?, r.num(7, 0.0)?],
            parts: [
                [r.num(8, 0.0)?, r.num(9, 1.0)?],
                [r.num(10, 0.0)?, r.num(11, 1.0)?],
            ],
            row: r.named(&MUTUAL),
        });
    }
    for r in reader.section("zero sequence transformer") {
        out.transformers.push(transformer(&r)?);
    }
    let first = if new { 2 } else { 1 };
    for r in reader.section("zero sequence switched shunt") {
        let blocks = first..r.fields.len();
        let mut columns = vec!["ibus".to_string()];
        columns.extend(new.then(|| "shntid".to_string()));
        columns.extend((1..=blocks.len()).map(|k| format!("bz{k}")));
        let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
        out.switched_shunts.push(Shunt {
            bus: r.own_bus(0)?,
            id: if new { r.id(1) } else { "1".into() },
            values: blocks.map(|i| r.num(i, 0.0)).collect::<Result<_, _>>()?,
            row: r.named(&columns),
        });
    }
    for r in reader.section("zero sequence fixed shunt") {
        out.fixed_shunts.push(Shunt {
            bus: r.own_bus(0)?,
            id: r.id(1),
            values: vec![r.num(2, 0.0)?, r.num(3, 0.0)?],
            row: r.named(&FIXED_SHUNT),
        });
    }
    let mut unread = |what: &'static str, rows: Vec<SourceRecord>| {
        if !rows.is_empty() {
            out.unread.push((what, rows));
        }
    };
    for (section, table, what) in [
        (
            "sequence induction machine",
            "seqindmach",
            "induction machine(s) with sequence data",
        ),
        (
            "fault contribution",
            "ncsfault",
            "line(s) of fault contributions of inverters",
        ),
        (
            "fault contribution of a machine",
            "ncsgen",
            "machine(s) with a fault contribution of an inverter",
        ),
    ] {
        let rows = reader.section(section);
        unread(what, rows.iter().map(|r| record(table, r, &[])).collect());
    }
    Ok(out)
}

fn transformer(r: &Record) -> Result<Transformer, PsseError> {
    let three = r.bus(2)? != 0;
    let pair = |i: usize| Ok::<_, PsseError>([r.num(i, 0.0)?, r.num(i + 1, 0.0)?]);
    let mut buses = vec![r.own_bus(0)?, r.own_bus(1)?];
    let (mut z, mut earthing) = (vec![pair(9)?], vec![pair(7)?, pair(11)?]);
    let (common, second) = if three {
        buses.push(r.bus(2)?);
        z.extend([pair(13)?, pair(17)?]);
        earthing.push(pair(15)?);
        (pair(19)?, [0.0; 2])
    } else {
        (pair(15)?, pair(13)?)
    };
    Ok(Transformer {
        buses,
        id: r.id(3),
        units: [r.int(4, 1)?, r.int(5, 1)?],
        code: r.maybe(6)?.map(|v| v as i64),
        z,
        earthing,
        common,
        second,
        row: r.named(if three {
            &THREE_WINDINGS
        } else {
            &TWO_WINDINGS
        }),
    })
}

/// What a winding is to the zero sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// A star that is earthed: current from the bus goes through.
    Earthed,
    /// A star that is not: no current.
    Open,
    /// A triangle: none from the bus, but the others' current has a way back.
    Delta,
}

/// The windings' connections by their transformer's code, if there are some with
/// the code's paths.
///
/// Of two windings: 1 through from one bus to the other, 2 and 3 from the first's
/// or the second's to ground, 4 none. Of three, 1 to 5 stand for a digit per
/// winding, and codes of three digits give them: 1 for through to the star, 2 for
/// to ground, not through the star, 3 for the star to ground, 4 for none.
pub fn connection(windings: usize, code: i64) -> Option<Vec<Connection>> {
    use Connection::{Delta, Earthed, Open};
    if windings == 2 {
        return Some(match code {
            1 => vec![Earthed, Earthed],
            2 => vec![Earthed, Delta],
            3 => vec![Delta, Earthed],
            4 => vec![Open, Open],
            _ => return None,
        });
    }
    let digits = match code {
        1 => [1, 1, 1],
        2 => [1, 1, 3],
        3 => [3, 1, 3],
        4 => [3, 3, 3],
        5 => [1, 3, 1],
        111..=999 => [code / 100, code / 10 % 10, code % 10],
        _ => return None,
    };
    // One winding to ground and the others open: the same as others that are
    // triangles without an impedance.
    if digits.contains(&2) {
        let one = digits.iter().filter(|&&d| d == 2).count() == 1;
        let rest = digits.iter().all(|d| matches!(d, 2 | 4));
        return (one && rest).then(|| {
            let of = |&d: &i64| if d == 2 { Earthed } else { Delta };
            digits.iter().map(of).collect()
        });
    }
    (digits.iter())
        .map(|d| match d {
            1 => Some(Earthed),
            3 => Some(Delta),
            4 => Some(Open),
            _ => None,
        })
        .collect()
}

/// A machine of the model.
pub(super) struct MachineAt {
    /// What its objects are keyed and called by.
    pub key: String,
    pub name: String,
    /// Its source impedance, per unit of `mbase`, if the file has one.
    pub source: Option<[f64; 2]>,
    pub id: String,
    pub kv: f64,
    /// The base of its impedances, and what CGMES has them per unit of, MVA.
    pub mbase: f64,
    pub rated: f64,
    /// Its own step-up transformer's impedance.
    pub step_up: [f64; 2],
}

/// A branch of the model.
pub(super) struct LineAt {
    pub id: String,
    pub class: &'static str,
    /// The bus of its first terminal.
    pub from: u64,
    pub terminals: [String; 2],
    pub kv: f64,
}

/// A transformer of the model.
pub(super) struct TransformerAt {
    pub id: String,
    pub buses: Vec<u64>,
    /// By winding: its end, that end's place in the order of CGMES, and its
    /// voltage at the present tap, kV.
    pub ends: Vec<(String, usize, f64)>,
    /// The base of the impedance between two windings, MVA.
    pub base: f64,
}

pub(super) enum Sections {
    /// All alike, of this many blocks.
    Alike(usize),
    /// A point for each section, in the order of the blocks, and how many
    /// sections each block has.
    Points(Vec<i64>, Vec<String>),
    /// Not in the order of the blocks.
    Other,
}

pub(super) struct ShuntAt {
    pub id: String,
    pub kv: f64,
    pub sections: Sections,
}

type BranchKey = (u64, u64, String);

fn branch_key(from: u64, to: u64, id: &str) -> BranchKey {
    (from.min(to), from.max(to), id.to_string())
}

/// Where the model has what the sequence data name.
#[derive(Default)]
pub(super) struct Places {
    /// The terminal of each bus's busbar.
    pub buses: HashMap<u64, String>,
    pub machines: HashMap<(u64, String), MachineAt>,
    lines: HashMap<BranchKey, LineAt>,
    transformers: HashMap<(Vec<u64>, String), TransformerAt>,
    pub fixed_shunts: HashMap<(u64, String), ShuntAt>,
    pub switched_shunts: HashMap<(u64, String), ShuntAt>,
}

impl Places {
    pub fn line(&mut self, to: u64, id: &str, at: LineAt) {
        self.lines.insert(branch_key(at.from, to, id), at);
    }

    pub fn transformer(&mut self, id: &str, at: TransformerAt) {
        let mut buses = at.buses.clone();
        buses.sort_unstable();
        self.transformers.insert((buses, id.to_string()), at);
    }
}

/// Writes `data` into the model; the machines' positive sequence too.
pub(super) fn write(
    b: &mut Builder,
    report: &mut Report,
    data: &Sequence,
    at: &Places,
    base_mva: f64,
) {
    let mut unknown = Vec::new();
    machines(b, report, data, at, &mut unknown);
    lines(b, report, data, at, base_mva, &mut unknown);
    mutuals(b, report, data, at, base_mva, &mut unknown);
    transformers(b, report, data, at, base_mva, &mut unknown);
    shunts(b, report, data, at, &mut unknown);
    report.lose(
        unknown,
        "record(s) of the sequence data for something the power flow data do not have, or have \
         as a switch",
    );
    for (what, rows) in &data.unread {
        report.lose(
            rows.clone(),
            &format!("{what}, which CGMES has no place for: not converted"),
        );
    }
}

fn machines(
    b: &mut Builder,
    report: &mut Report,
    data: &Sequence,
    at: &Places,
    unknown: &mut Vec<SourceRecord>,
) {
    let (mut as_positive, mut no_zero, mut earthing) = (0, Vec::new(), Vec::new());
    for m in &data.machines {
        let record = SourceRecord::new("seqmachine", format!("{} {}", m.bus, m.id), m.row.clone());
        let Some(place) = at.machines.get(&(m.bus, m.id.clone())) else {
            unknown.push(record);
            continue;
        };
        let id = &place.id;
        let record = record.at([id]);
        let [rt, xt] = place.step_up;
        // CGMES has them per unit of the rating.
        let per_unit = place.rated / place.mbase;
        let ohm = place.kv * place.kv / place.mbase;
        if let Some(r) = m.r {
            b.set_num(id, "SynchronousMachine.r", (r + rt) * ohm);
        }
        let names = ["satDirectSubtransX", "satDirectTransX", "satDirectSyncX"];
        for (name, x) in names.into_iter().zip(m.x) {
            if let Some(x) = x.filter(|&x| x > 0.0) {
                let name = format!("SynchronousMachine.{name}");
                b.set_num(id, &name, (x + xt) * per_unit);
            }
        }
        let x2 = m.negative[1].or(m.x[0]);
        as_positive += usize::from(m.negative[1].is_none());
        if let Some(x2) = x2 {
            let r2 = m.negative[0].or(m.r).unwrap_or(0.0);
            b.set_num(id, "SynchronousMachine.r2", (r2 + rt) * per_unit);
            b.set_num(id, "SynchronousMachine.x2", (x2 + xt) * per_unit);
        }
        // What the zero sequence sees through a step-up transformer is up to how
        // that is connected, which no column says.
        let Some(x0) = m.zero[1].filter(|_| place.step_up == [0.0; 2]) else {
            no_zero.push(record);
            continue;
        };
        let r0 = m.zero[0].unwrap_or(0.0);
        let earthed = x0.abs() < OPEN && r0.abs() < OPEN;
        b.set_num(id, "SynchronousMachine.r0", r0 * per_unit);
        b.set_num(id, "SynchronousMachine.x0", x0 * per_unit);
        b.set_flag(id, "SynchronousMachine.earthing", earthed);
        let known = m.units == 3 || m.earthing == [0.0; 2];
        if earthed {
            let [r, x] = if known { m.earthing } else { [0.0; 2] };
            b.set_num(id, "SynchronousMachine.earthingStarPointR", r);
            b.set_num(id, "SynchronousMachine.earthingStarPointX", x);
        }
        if !known {
            earthing.push(record);
        }
    }
    report.note(
        as_positive,
        "machine(s) without a negative sequence reactance given the subtransient one",
    );
    report.lose(
        no_zero,
        "machine(s) without a zero sequence reactance, or behind a step-up transformer of their \
         own (XTRAN): written without one, as not earthed",
    );
    report.lose(
        earthing,
        "machine(s) whose earthing impedance is not in ohms: its base is not known, and it is \
         written as none",
    );
}

fn lines(
    b: &mut Builder,
    report: &mut Report,
    data: &Sequence,
    at: &Places,
    base_mva: f64,
    unknown: &mut Vec<SourceRecord>,
) {
    let (mut uneven, mut without) = (Vec::new(), Vec::new());
    for l in &data.lines {
        let key = format!("{}-{} {}", l.from, l.to, l.id);
        let record = SourceRecord::new("seqline", key, l.row.clone());
        let Some(place) = at.lines.get(&branch_key(l.from, l.to, &l.id)) else {
            // Switches are listed too, without an impedance.
            if [l.r, l.x, l.b] != [0.0; 3] {
                unknown.push(record);
            }
            continue;
        };
        let record = record.at([&place.id]);
        let ohm = place.kv * place.kv / base_mva;
        let id = &place.id;
        match place.class {
            "ACLineSegment" => {
                let [mut g0, mut b0] = [0.0, l.b];
                if l.ends[0] == l.ends[1] {
                    g0 += 2.0 * l.ends[0][0];
                    b0 += 2.0 * l.ends[0][1];
                } else {
                    uneven.push(record);
                }
                b.set_num(id, "ACLineSegment.r0", l.r * ohm);
                b.set_num(id, "ACLineSegment.x0", l.x * ohm);
                b.set_num(id, "ACLineSegment.g0ch", g0 / ohm);
                b.set_num(id, "ACLineSegment.b0ch", b0 / ohm);
            }
            "SeriesCompensator" => {
                b.set_num(id, "SeriesCompensator.r0", l.r * ohm);
                b.set_num(id, "SeriesCompensator.x0", l.x * ohm);
            }
            "EquivalentBranch" => {
                for end in ["12", "21"] {
                    b.set_num(id, &format!("EquivalentBranch.zeroR{end}"), l.r * ohm);
                    b.set_num(id, &format!("EquivalentBranch.zeroX{end}"), l.x * ohm);
                }
            }
            // Between two base voltages.
            _ => without.push(record),
        }
    }
    report.lose(
        uneven,
        "line(s) whose zero sequence shunts at the two ends differ: written without them",
    );
    report.lose(
        without,
        "branch(es) between two base voltages, written as transformers, whose zero sequence data \
         are not converted: there is no connection code",
    );
}

fn mutuals(
    b: &mut Builder,
    report: &mut Report,
    data: &Sequence,
    at: &Places,
    base_mva: f64,
    unknown: &mut Vec<SourceRecord>,
) {
    let mut partial = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for m in &data.mutuals {
        let of = m.lines.each_ref().map(|(i, j, id)| format!("{i}-{j}:{id}"));
        let key = of.join("/");
        let record = SourceRecord::new("seqmutual", &key, m.row.clone());
        let places = m.lines.each_ref().map(|(i, j, id)| {
            let place = at.lines.get(&branch_key(*i, *j, id));
            place.filter(|p| p.class == "ACLineSegment")
        });
        let [Some(one), Some(two)] = places else {
            unknown.push(record);
            continue;
        };
        let n = seen.entry(key.clone()).or_default();
        *n += 1;
        let key = match n {
            1 => format!("mutual:{key}"),
            n => format!("mutual:{key}#{n}"),
        };
        let id = b.add("MutualCoupling", &key, &of.join(" and "));
        // The current is counted from the first bus named.
        for (attr, place, line) in [
            ("MutualCoupling.First_Terminal", one, &m.lines[0]),
            ("MutualCoupling.Second_Terminal", two, &m.lines[1]),
        ] {
            let side = usize::from(place.from != line.0);
            b.link(&id, attr, &place.terminals[side]);
        }
        let ohm = one.kv * two.kv / base_mva;
        b.num(&id, "MutualCoupling.r0", m.z[0] * ohm);
        b.num(&id, "MutualCoupling.x0", m.z[1] * ohm);
        for name in [
            "g0ch",
            "b0ch",
            "distance11",
            "distance12",
            "distance21",
            "distance22",
        ] {
            b.num(&id, &format!("MutualCoupling.{name}"), 0.0);
        }
        if m.parts != [[0.0, 1.0]; 2] {
            partial.push(record.at([&id]));
        }
    }
    report.note(
        data.mutuals.len(),
        "mutual impedance(s) of lines in the zero sequence",
    );
    report.lose(
        partial,
        "of these for a part of a line, which CGMES has in km and the file as a share of a length \
         it does not have: written without the part",
    );
}

fn transformers(
    b: &mut Builder,
    report: &mut Report,
    data: &Sequence,
    at: &Places,
    base_mva: f64,
    unknown: &mut Vec<SourceRecord>,
) {
    let (mut assumed, mut unread, mut earthing, mut units) =
        (0, Vec::new(), Vec::new(), Vec::new());
    for t in &data.transformers {
        let mut buses = t.buses.clone();
        let names: Vec<String> = buses.iter().map(u64::to_string).collect();
        let key = format!("{} {}", names.join("-"), t.id);
        let record = SourceRecord::new("seqtransformer", key, t.row.clone());
        buses.sort_unstable();
        let Some(place) = at.transformers.get(&(buses, t.id.clone())) else {
            unknown.push(record);
            continue;
        };
        let record = record.at([&place.id]);
        let code = t.code.unwrap_or(4);
        assumed += usize::from(t.code.is_none());
        // The windings are in the order of the sequence data's buses.
        let Some(connections) = connection(t.buses.len(), code) else {
            unread.push(record);
            continue;
        };
        // Which base each winding of a star has is not known.
        if !(t.units[0] == 1 || t.units[0] == 2 && t.buses.len() == 2) {
            units.push(record);
            continue;
        }
        let place_of = |k: usize| {
            let winding = place.buses.iter().position(|&bus| bus == t.buses[k]);
            winding.expect("a transformer is found by its buses")
        };
        // Per unit on the system base.
        let on_system = |unit: i64, v: [f64; 2]| {
            let factor = if unit == 2 {
                base_mva / place.base
            } else {
                1.0
            };
            v.map(|v| v * factor)
        };
        let grounds_alone = t.buses.len() == 3 && code > 100 && code.to_string().contains('2');
        let mut lost = t.common != [0.0; 2] || t.second != [0.0; 2];
        for (k, &how) in connections.iter().enumerate() {
            let (end, number, kv) = &place.ends[place_of(k)];
            let ohm = kv * kv / base_mva;
            let kind = match how {
                Connection::Earthed => "Yn",
                Connection::Open => "Y",
                Connection::Delta => "D",
            };
            let kind = format!("WindingConnection.{kind}");
            b.set_value(end, "PowerTransformerEnd.connectionKind", &kind);
            b.set_flag(end, "TransformerEnd.grounded", how == Connection::Earthed);
            // Of two windings, end 1 has the impedance.
            let z = match t.z[..] {
                [z] if *number == 1 => on_system(t.units[0], z),
                [_] => [0.0; 2],
                _ if grounds_alone && how == Connection::Delta => [0.0, SHORT],
                _ => t.z[k],
            };
            b.set_num(end, "PowerTransformerEnd.r0", z[0] * ohm);
            b.set_num(end, "PowerTransformerEnd.x0", z[1] * ohm);
            // PSS/E's zero sequence has no magnetising branch.
            b.set_num(end, "PowerTransformerEnd.g0", 0.0);
            b.set_num(end, "PowerTransformerEnd.b0", 0.0);
            if how == Connection::Earthed {
                b.set_num(end, "TransformerEnd.rground", 0.0);
                b.set_num(end, "TransformerEnd.xground", 0.0);
            }
            if t.earthing[k] == [0.0; 2] {
                continue;
            }
            if how == Connection::Earthed
                && (matches!(t.units[1], 1 | 3) || t.units[1] == 2 && t.buses.len() == 2)
            {
                let [r, x] = if t.units[1] == 3 {
                    t.earthing[k]
                } else {
                    on_system(t.units[1], t.earthing[k]).map(|v| v * ohm)
                };
                b.set_num(end, "TransformerEnd.rground", r);
                b.set_num(end, "TransformerEnd.xground", x);
            } else {
                lost = true;
            }
        }
        if lost {
            earthing.push(record);
        }
    }
    report.note(
        assumed,
        "transformer(s) without a connection code taken for code 4: no path in the zero sequence",
    );
    report.lose(
        unread,
        "transformer(s) whose connection code is not converted: their windings are written as \
         stars that are not earthed",
    );
    report.lose(
        units,
        "transformer(s) whose zero sequence impedance is in units that are not read",
    );
    report.lose(
        earthing,
        "transformer(s) with an earthing impedance, or a second impedance, that their connection \
         has no place for",
    );
}

fn shunts(
    b: &mut Builder,
    report: &mut Report,
    data: &Sequence,
    at: &Places,
    unknown: &mut Vec<SourceRecord>,
) {
    for s in &data.fixed_shunts {
        let key = format!("{} {}", s.bus, s.id);
        let Some(place) = at.fixed_shunts.get(&(s.bus, s.id.clone())) else {
            unknown.push(SourceRecord::new("seqfixshunt", key, s.row.clone()));
            continue;
        };
        let siemens = 1.0 / (place.kv * place.kv);
        let id = &place.id;
        b.set_num(
            id,
            "LinearShuntCompensator.g0PerSection",
            s.values[0] * siemens,
        );
        b.set_num(
            id,
            "LinearShuntCompensator.b0PerSection",
            s.values[1] * siemens,
        );
    }
    let mut unlike = Vec::new();
    for s in &data.switched_shunts {
        let record = SourceRecord::new("seqswshunt", format!("{} {}", s.bus, s.id), s.row.clone());
        let Some(place) = at.switched_shunts.get(&(s.bus, s.id.clone())) else {
            unknown.push(record);
            continue;
        };
        let siemens = 1.0 / (place.kv * place.kv);
        let of = |k: usize| s.values.get(k).copied().unwrap_or(0.0) * siemens;
        match &place.sections {
            Sections::Alike(blocks) if (0..*blocks).all(|k| of(k) == of(0)) => {
                b.set_num(&place.id, "LinearShuntCompensator.g0PerSection", 0.0);
                b.set_num(&place.id, "LinearShuntCompensator.b0PerSection", of(0));
            }
            Sections::Points(blocks, points) => {
                let steps = (blocks.iter().enumerate())
                    .flat_map(|(k, &n)| std::iter::repeat_n(of(k), n.clamp(0, 999) as usize));
                let mut sum = 0.0;
                for (point, step) in points.iter().zip(steps) {
                    sum += step;
                    b.set_num(point, "NonlinearShuntCompensatorPoint.g0", 0.0);
                    b.set_num(point, "NonlinearShuntCompensatorPoint.b0", sum);
                }
            }
            _ => unlike.push(record.at([&place.id])),
        }
    }
    report.lose(
        unlike,
        "switched shunt(s) whose zero sequence susceptance is not that of the sections written: \
         left out",
    );
}

#[cfg(test)]
mod tests {
    use super::Connection::{Delta, Earthed, Open};
    use super::*;

    #[test]
    fn a_connection_has_the_paths_of_its_code() {
        assert_eq!(connection(2, 2), Some(vec![Earthed, Delta]));
        assert_eq!(connection(2, 3), Some(vec![Delta, Earthed]));
        // 12 is 2 with more impedances, which is not read.
        assert_eq!(connection(2, 12), None);
        // One digit is short for three.
        assert_eq!(connection(3, 2), connection(3, 113));
        assert_eq!(connection(3, 143), Some(vec![Earthed, Open, Delta]));
        assert_eq!(connection(3, 244), Some(vec![Earthed, Delta, Delta]));
        assert_eq!(connection(3, 214), None);
        assert_eq!(connection(3, 171), None);
    }
}
