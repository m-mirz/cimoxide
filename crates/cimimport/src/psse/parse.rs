//! Reading a PSS/E `.raw` file: the records as written, nothing converted. A
//! `.rawx` file is brought to the same records first ([`super::rawx`]).
//!
//! A file is a header, two title lines and one section after another, each
//! ended by a record of a lone `0`. Sections are told apart by their place, not
//! by the text after that `0`, which every writer words differently. Values are
//! separated by commas, blanks or both; two commas in a row, or a record that
//! ends early, mean the default. Quotes hold names, a `/` outside them starts a
//! comment, and so does a line that begins with `@!`.
//!
//! Versions 32 and 33 have the same layout as far as it is read here. Version
//! 35 adds two sections and columns within others, and is read by its own
//! column numbers. Version 34 is close to 35, but no file was at hand to test
//! it with, so it is refused as every other version is, rather than misread.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;

use super::rawx;
use crate::source::{Fields, SourceRecord, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum PsseError {
    /// A file whose first record is no PSS/E header.
    NotRaw(String),
    /// A `.seq` file that does not begin as sequence data do.
    NotSeq(String),
    /// A `.dyr` file whose records are none of dynamic data.
    NotDyr(String),
    /// What is wrong with a file beside the power flow data, by its name.
    Added(String, Box<PsseError>),
    /// A version of the format that is not read.
    Version(String),
    /// A record that does not hold what its section asks for.
    Parse {
        /// `line 12`, or `row 3` of a table.
        place: String,
        section: &'static str,
        message: String,
    },
    /// A record naming a bus the file does not define.
    UnknownBus { section: &'static str, bus: u64 },
    /// Something the file says that is refused rather than read wrongly.
    Unsupported(String),
}

impl fmt::Display for PsseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PsseError::NotRaw(why) => write!(
                f,
                "not a PSS/E power flow file: {why} (camera images are called .raw too)"
            ),
            PsseError::NotSeq(why) => write!(f, "not PSS/E sequence data: {why}"),
            PsseError::NotDyr(why) => write!(f, "not PSS/E dynamic data: {why}"),
            PsseError::Added(name, e) => write!(f, "{name}: {e}"),
            PsseError::Version(version) => write!(
                f,
                "PSS/E version {version} is not read; versions 32, 33 and 35 are"
            ),
            PsseError::Parse {
                place,
                section,
                message,
            } => write!(f, "{place}, {section} data: {message}"),
            PsseError::UnknownBus { section, bus } => write!(
                f,
                "{section} data name bus {bus}, which bus data does not define"
            ),
            PsseError::Unsupported(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for PsseError {}

/// One value of a record. A default is empty and not quoted.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Field {
    pub(super) text: String,
    pub(super) quoted: bool,
}

impl Field {
    fn value(&self) -> Value {
        let text = self.text.trim();
        match number(text).filter(|_| !self.quoted) {
            Some(v) => Value::Number(v),
            None => Value::Text(text.to_string()),
        }
    }
}

/// One line of data, split into its values.
#[derive(Debug, Clone)]
pub(super) struct Record {
    /// Its line, or its row where it is from a table.
    pub(super) line: usize,
    pub(super) section: &'static str,
    /// The names of its columns, where it is from a table.
    pub(super) columns: Option<&'static [&'static str]>,
    pub(super) fields: Vec<Field>,
    /// The values of columns that are not known, where it is from a table.
    pub(super) more: Fields,
}

impl Record {
    fn place(&self) -> String {
        let kind = if self.columns.is_some() {
            "row"
        } else {
            "line"
        };
        format!("{kind} {}", self.line)
    }

    /// How column `i` is called in a message.
    fn column(&self, i: usize) -> String {
        match self.columns.and_then(|c| c.get(i)) {
            Some(name) => name.to_string(),
            None => (i + 1).to_string(),
        }
    }

    pub(super) fn error(&self, message: impl Into<String>) -> PsseError {
        PsseError::Parse {
            place: self.place(),
            section: self.section,
            message: message.into(),
        }
    }

    fn given(&self, i: usize) -> Option<&str> {
        self.fields
            .get(i)
            .map(|f| f.text.trim())
            .filter(|t| !t.is_empty())
    }

    /// The text of column `i`, without the blanks it is padded with.
    pub(super) fn text(&self, i: usize) -> String {
        self.given(i).unwrap_or_default().to_string()
    }

    pub(super) fn num(&self, i: usize, default: f64) -> Result<f64, PsseError> {
        Ok(self.maybe(i)?.unwrap_or(default))
    }

    pub(super) fn maybe(&self, i: usize) -> Result<Option<f64>, PsseError> {
        let Some(text) = self.given(i) else {
            return Ok(None);
        };
        number(text)
            .map(Some)
            .ok_or_else(|| self.error(format!("column {} is no number: {text}", self.column(i))))
    }

    pub(super) fn int(&self, i: usize, default: i64) -> Result<i64, PsseError> {
        let v = self.num(i, default as f64)?;
        if v.fract() != 0.0 || v.abs() > 1e15 {
            return Err(self.error(format!("column {} is no whole number: {v}", self.column(i))));
        }
        Ok(v as i64)
    }

    /// A bus number. The sign some columns give it is dropped: it says which
    /// end is metered, or which side a control acts on.
    pub(super) fn bus(&self, i: usize) -> Result<u64, PsseError> {
        Ok(self.int(i, 0)?.unsigned_abs())
    }

    /// A bus number that has to be there.
    pub(super) fn own_bus(&self, i: usize) -> Result<u64, PsseError> {
        match self.bus(i)? {
            0 => Err(self.error(format!("column {} has no bus number", self.column(i)))),
            bus => Ok(bus),
        }
    }

    /// An identifier, `1` where none is given.
    pub(super) fn id(&self, i: usize) -> String {
        self.given(i).unwrap_or("1").to_string()
    }

    /// The values given, named by the record's own columns, or else by
    /// `columns`: `.rawx` has a name for each, a `.raw` file for none.
    pub(super) fn named(&self, columns: &[&str]) -> Fields {
        let columns = self.columns.unwrap_or(columns);
        let given = self.fields.iter().enumerate();
        given
            .filter(|(_, f)| !f.text.trim().is_empty())
            .map(|(i, f)| {
                let name = match columns.get(i) {
                    Some(names) => names.split('|').next().unwrap_or(names).to_string(),
                    None => format!("column{}", i + 1),
                };
                (name, f.value())
            })
            .chain(self.more.iter().cloned())
            .collect()
    }

    /// Refuses a record with more than `columns` values: what is in them would
    /// be read as something else.
    pub(super) fn at_most(&self, columns: usize) -> Result<(), PsseError> {
        match self.fields.len() {
            n if n > columns => Err(self.error(format!(
                "{n} values, and PSS/E has {columns}: the file is of another program"
            ))),
            _ => Ok(()),
        }
    }

    fn is_end(&self) -> bool {
        self.fields.first().is_some_and(|f| {
            !f.quoted
                && f.text == "0"
                && self.fields.get(1).is_none_or(|f| number(&f.text).is_none())
        })
    }

    fn is_quit(&self) -> bool {
        self.fields.len() == 1
            && !self.fields[0].quoted
            && self.fields[0].text.eq_ignore_ascii_case("q")
    }
}

/// A Fortran real: `1.5`, `.5`, `-.`, `1E3`, `1D3`.
fn number(text: &str) -> Option<f64> {
    if text
        .bytes()
        .any(|b| !(b.is_ascii_digit() || b"+-.eEdD".contains(&b)))
    {
        return None;
    }
    let text = text.replace(['d', 'D'], "E");
    // Some writers drop every digit of a zero.
    if matches!(text.as_str(), "." | "-." | "+.") {
        return Some(0.0);
    }
    text.parse().ok().filter(|v: &f64| v.is_finite())
}

/// The values of a line, up to its comment.
fn split(line: &str) -> Vec<Field> {
    let mut fields = Vec::new();
    // Whether a value has been read since the last comma.
    let mut filled = false;
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            '/' => break,
            ',' => {
                chars.next();
                if !filled {
                    fields.push(Field::default());
                }
                filled = false;
            }
            '\'' | '"' => {
                chars.next();
                let text: String = chars.by_ref().take_while(|&d| d != c).collect();
                fields.push(Field { text, quoted: true });
                filled = true;
            }
            c if c.is_whitespace() => {
                chars.next();
            }
            _ => {
                let mut text = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, ',' | '/' | '\'' | '"') {
                        break;
                    }
                    text.push(c);
                    chars.next();
                }
                fields.push(Field {
                    text,
                    quoted: false,
                });
                filled = true;
            }
        }
    }
    fields
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bus {
    pub number: u64,
    pub name: String,
    pub base_kv: f64,
    /// 1 load, 2 generator, 3 swing, 4 isolated.
    pub kind: i64,
    pub area: i64,
    pub zone: i64,
    pub vm: f64,
    pub va: f64,
    /// Normal and emergency, highest and lowest, per unit, where given.
    pub normal: [Option<f64>; 2],
    pub emergency: [Option<f64>; 2],
}

/// Powers in MW and Mvar: a constant one, and one at 1 pu each of a constant
/// current and a constant admittance.
#[derive(Debug, Clone, PartialEq)]
pub struct Load {
    pub bus: u64,
    pub id: String,
    pub on: bool,
    pub power: [f64; 2],
    pub current: [f64; 2],
    /// Its reactive part is positive for a capacitive load, against the others.
    pub admittance: [f64; 2],
    /// Of the generation among the consumers, which is not in the powers
    /// above, and whether it runs. Version 35 has it.
    pub generation: [f64; 2],
    pub generation_on: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FixedShunt {
    pub bus: u64,
    pub id: String,
    pub on: bool,
    /// MW and Mvar at 1 pu, a capacitor's positive.
    pub g: f64,
    pub b: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    pub bus: u64,
    pub id: String,
    pub pg: f64,
    pub qg: f64,
    pub qt: f64,
    pub qb: f64,
    pub vs: f64,
    /// The bus whose voltage it holds, 0 its own.
    pub ireg: u64,
    pub mbase: f64,
    /// The impedance behind which its voltage is in a fault, per unit on
    /// `mbase`. `None` for PSS/E's default, which tells nothing.
    pub source: Option<[f64; 2]>,
    /// Of its own step-up transformer, on the same base.
    pub xtran: [f64; 2],
    pub on: bool,
    pub rmpct: f64,
    pub pt: f64,
    pub pb: f64,
    /// Not 0: a wind machine.
    pub wmod: i64,
    /// The ratio of its own step-up transformer.
    pub gtap: f64,
    /// The owners and their shares, where there is more than one.
    pub owners: Fields,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Branch {
    pub from: u64,
    pub to: u64,
    pub id: String,
    pub name: String,
    pub r: f64,
    pub x: f64,
    pub b: f64,
    pub rates: [f64; 3],
    /// The shunt at each end, per unit: conductance and susceptance.
    pub end_shunts: [[f64; 2]; 2],
    pub on: bool,
    /// The owners and their shares, where there is more than one.
    pub owners: Fields,
}

/// An induction machine, a motor's powers positive. Its impedances are per unit
/// on `mbase`.
#[derive(Debug, Clone, PartialEq)]
pub struct InductionMachine {
    pub bus: u64,
    pub id: String,
    pub on: bool,
    /// Whether `mbase` is the apparent power it draws, in MVA, and not its
    /// mechanical one, in MW.
    pub apparent: bool,
    pub mbase: f64,
    /// 0: that of its bus.
    pub rated_kv: f64,
    /// Whether `set` is the electrical power and not the mechanical one, MW.
    pub electrical: bool,
    pub set: f64,
    pub ra: f64,
    pub xa: f64,
    pub xm: f64,
    /// Of the rotor's cages, 999 where not given.
    pub r1: f64,
    pub x1: f64,
    pub r2: f64,
    pub x2: f64,
    pub x3: f64,
    /// Its row, by column.
    pub row: Fields,
}

/// A FACTS device: a shunt part at `bus`, and a series one if it leads to
/// another bus.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub name: String,
    pub bus: u64,
    /// 0: it has no series part.
    pub to: u64,
    /// 0 out of service.
    pub mode: i64,
    /// The voltage its shunt part holds, per unit.
    pub vset: f64,
    /// The highest current of the shunt part, in MVA at 1 pu.
    pub shunt: f64,
    /// The bus whose voltage it holds, 0 its own.
    pub controlled: u64,
    /// Its row, by column.
    pub row: Fields,
}

/// A system switching device of version 35: 2 a breaker, 3 a disconnector.
#[derive(Debug, Clone, PartialEq)]
pub struct Switch {
    pub from: u64,
    pub to: u64,
    pub id: String,
    pub name: String,
    pub closed: bool,
    pub normally_closed: bool,
    pub kind: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Winding {
    pub bus: u64,
    pub ratio: f64,
    pub nominal_kv: f64,
    pub angle: f64,
    pub rates: [f64; 3],
    /// 1 voltage, 2 reactive power, 3 active power, 4 a DC line, 5 active power
    /// of an asymmetric phase shifter; negative, switched off.
    pub control: i64,
    pub controlled: u64,
    /// The highest and the lowest tap, or phase shift.
    pub range: [f64; 2],
    /// The highest and the lowest value of what is controlled.
    pub band: [f64; 2],
    pub positions: i64,
    /// The impedance correction table, 0 none.
    pub table: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transformer {
    /// Where it is in the file, for a message.
    pub place: String,
    pub id: String,
    pub name: String,
    /// The codes that say what units the windings, the impedances and the
    /// magnetising admittance are in.
    pub cw: i64,
    pub cz: i64,
    pub cm: i64,
    pub mag: [f64; 2],
    pub status: i64,
    /// Resistance, reactance and MVA base between windings 1 and 2 and, of
    /// three, 2 and 3, and 3 and 1.
    pub impedance: Vec<[f64; 3]>,
    /// Two or three.
    pub windings: Vec<Winding>,
    /// The owners and their shares, where there is more than one.
    pub owners: Fields,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub number: i64,
    /// What it is to export, MW, and the tolerance.
    pub export: f64,
    pub tolerance: f64,
    pub name: String,
}

/// A line-commutated converter.
#[derive(Debug, Clone, PartialEq)]
pub struct Converter {
    pub bus: u64,
    pub bridges: f64,
    /// The highest and the lowest firing angle, or an inverter's margin angle,
    /// in degrees.
    pub angles: [f64; 2],
    /// The commutating impedance of a bridge, ohms.
    pub commutating: [f64; 2],
    /// The primary's base voltage, kV, and the ratio and tap of its transformer.
    pub base_kv: f64,
    pub ratio: f64,
    pub tap: f64,
    /// The highest and the lowest tap, and the size of a step.
    pub steps: [f64; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct DcLine {
    pub name: String,
    /// 0 blocked, 1 power, 2 current.
    pub mode: i64,
    pub resistance: f64,
    /// MW, the inverter's where negative, or A.
    pub setting: f64,
    /// kV, and the resistance it is compounded by.
    pub voltage: f64,
    pub compounding: f64,
    pub rectifier: Converter,
    pub inverter: Converter,
    /// Its rows.
    pub rows: Vec<SourceRecord>,
}

/// One end of a DC line with voltage source converters.
#[derive(Debug, Clone, PartialEq)]
pub struct VoltageSourceConverter {
    pub bus: u64,
    /// 0 out of service, 1 holds the DC voltage, 2 the active power.
    pub kind: i64,
    /// 1 holds an AC voltage, 2 a power factor.
    pub mode: i64,
    /// The DC voltage in kV, or the active power in MW, positive where the
    /// converter feeds the AC network.
    pub dc_setting: f64,
    /// The AC voltage per unit, or the power factor.
    pub ac_setting: f64,
    /// Losses: constant in kW, kW per A, and the least in kW.
    pub losses: [f64; 3],
    /// MVA, 0 without a limit.
    pub rating: f64,
    /// Mvar, highest and lowest.
    pub q_limits: [f64; 2],
    /// The bus whose voltage it holds, 0 its own.
    pub controlled: u64,
    pub share: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VscLine {
    pub name: String,
    pub on: bool,
    pub resistance: f64,
    pub converters: [VoltageSourceConverter; 2],
    /// Its rows.
    pub rows: Vec<SourceRecord>,
}

/// A bus of a multi-terminal DC line.
#[derive(Debug, Clone, PartialEq)]
pub struct DcBus {
    pub number: i64,
    /// The AC bus whose converter is here, 0 none.
    pub bus: u64,
    pub name: String,
    /// The DC bus the converter's other side is at, 0 the ground.
    pub second: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DcLink {
    pub from: i64,
    pub to: i64,
    pub id: String,
    pub resistance: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultiTerminal {
    pub name: String,
    /// 0 blocked, 1 power, 2 current.
    pub mode: i64,
    /// The AC bus of the converter that holds the DC voltage.
    pub holder: u64,
    /// Each converter with its setting: kV of the one that holds the voltage,
    /// MW or A of the others, negative for an inverter.
    pub converters: Vec<(Converter, f64)>,
    pub buses: Vec<DcBus>,
    pub links: Vec<DcLink>,
    /// Its rows.
    pub rows: Vec<SourceRecord>,
}

/// An impedance correction table: a winding's ratio per unit, or its phase
/// shift in degrees, and what the impedance is multiplied by there, a complex
/// number.
pub type Correction = Vec<(f64, [f64; 2])>;

#[derive(Debug, Clone, PartialEq)]
pub struct SwitchedShunt {
    pub bus: u64,
    /// `1` before version 35, which allows one per bus only.
    pub id: String,
    pub on: bool,
    /// 0 locked, 1 discrete and 2 continuous for a voltage, above that for
    /// something else.
    pub mode: i64,
    /// Whether its blocks switch in any combination, not in their order.
    pub any_order: bool,
    /// The band, highest and lowest.
    pub band: [f64; 2],
    /// The bus it controls, 0 its own.
    pub controlled: u64,
    /// Mvar at 1 pu it has now.
    pub initial: f64,
    /// Number of steps and Mvar each, in the order they are switched.
    pub blocks: Vec<(i64, f64)>,
    /// Its row, by column.
    pub row: Fields,
}

/// A substation of version 35: its name and the buses its nodes are on.
#[derive(Debug, Clone, PartialEq)]
pub struct Substation {
    pub number: i64,
    pub name: String,
    pub buses: Vec<u64>,
    /// Its nodes and switching devices.
    pub nodes: usize,
    pub switches: usize,
    /// Latitude and longitude, where given.
    pub place: Option<[f64; 2]>,
    /// The rows of its nodes, each with its bus, and of its switching devices.
    pub inside: Vec<(u64, SourceRecord)>,
}

/// The records of a file, as written.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Case {
    pub version: i64,
    pub base_mva: f64,
    pub titles: [String; 2],
    pub buses: Vec<Bus>,
    pub loads: Vec<Load>,
    pub fixed_shunts: Vec<FixedShunt>,
    pub machines: Vec<Machine>,
    pub branches: Vec<Branch>,
    pub switches: Vec<Switch>,
    pub transformers: Vec<Transformer>,
    pub areas: Vec<Area>,
    pub dc_lines: Vec<DcLine>,
    pub vsc_lines: Vec<VscLine>,
    pub multi_terminals: Vec<MultiTerminal>,
    /// By number.
    pub corrections: BTreeMap<i64, Correction>,
    pub switched_shunts: Vec<SwitchedShunt>,
    pub facts: Vec<Facts>,
    pub induction: Vec<InductionMachine>,
    pub substations: Vec<Substation>,
    /// What is in the file and not read any further: what it is, and its rows.
    pub unread: Vec<(&'static str, Vec<SourceRecord>)>,
}

/// The records of a file, section by section.
pub(super) enum Reader {
    /// Of a `.raw` file, whose sections follow one another.
    Lines {
        records: std::vec::IntoIter<Record>,
        ended: bool,
    },
    /// Of a `.rawx` file: the records of each section, one after another where
    /// it is there more than once, and the rows of tables that are not known.
    Tables {
        sections: HashMap<&'static str, VecDeque<Vec<Record>>>,
        unknown: Vec<SourceRecord>,
    },
}

impl Reader {
    /// The records of the next section, without the `0` that ends it. After the
    /// end of the file every section is empty: a file may stop after any.
    pub(super) fn section(&mut self, name: &'static str) -> Vec<Record> {
        let (records, ended) = match self {
            Self::Lines { records, ended } => (records, ended),
            Self::Tables { sections, .. } => {
                let of = sections.get_mut(name);
                return of.and_then(VecDeque::pop_front).unwrap_or_default();
            }
        };
        let mut out = Vec::new();
        while !*ended {
            match records.next() {
                None => *ended = true,
                Some(r) if r.is_quit() => *ended = true,
                Some(r) if r.is_end() => break,
                Some(mut r) => {
                    r.section = name;
                    out.push(r);
                }
            }
        }
        out
    }
}

/// The rows `records` of `table`, told apart by their first `key` columns.
fn rows(table: &str, key: usize, columns: &[&str], records: &[Record]) -> Vec<SourceRecord> {
    records
        .iter()
        .map(|r| SourceRecord::new(table, key_of(r, key), r.named(columns)))
        .collect()
}

/// `1`, `1-2` or `1-2 id`, of the first `columns` columns.
fn key_of(r: &Record, columns: usize) -> String {
    match columns {
        1 => r.text(0),
        2 => format!("{}-{}", r.text(0), r.text(1)),
        _ => format!("{}-{} {}", r.text(0), r.text(1), r.text(2)),
    }
}

/// The owners of a record and their shares, from column `at`, if it has several.
fn owners(r: &Record, at: usize) -> Fields {
    let several = r.maybe(at + 2).is_ok_and(|v| v.is_some_and(|v| v != 0.0));
    if !several {
        return Fields::new();
    }
    ["o1", "f1", "o2", "f2", "o3", "f3", "o4", "f4"]
        .into_iter()
        .zip(at..)
        .filter_map(|(name, i)| Some((name.to_string(), Value::Number(r.maybe(i).ok()??))))
        .collect()
}

/// GNE devices: each a record that says how many buses and values it has, and
/// the lines of the values.
fn gne_devices(records: &[Record]) -> Vec<SourceRecord> {
    let mut out: Vec<SourceRecord> = Vec::new();
    for r in records {
        let count = r.maybe(2).ok().flatten().filter(|_| r.fields[0].quoted);
        if let Some(count) = count {
            // Some files give a second bus of a device that has one, as 0.
            let count = (count.clamp(0.0, 99.0) as usize).max(r.fields.len().saturating_sub(9));
            let buses: Vec<String> = (1..=count).map(|k| format!("bus{k}")).collect();
            let mut columns = vec!["name", "model", "nterm"];
            columns.extend(buses.iter().map(String::as_str));
            columns.extend(["nreal", "nintg", "nchar", "stat", "owner", "nmet"]);
            let key = r.text(0);
            out.push(SourceRecord::new("gne", key, r.named(&columns)));
        } else if let Some(device) = out.last_mut() {
            let line: Vec<&str> = r.fields.iter().map(|f| f.text.trim()).collect();
            let name = format!("line{}", r.line);
            device.fields.push((name, Value::Text(line.join(","))));
        }
    }
    out
}

/// Records that belong together: the `count` ones from `records`, the first of
/// them already read as `first`.
fn following<const N: usize>(
    first: &Record,
    records: &mut std::vec::IntoIter<Record>,
) -> Result<[Record; N], PsseError> {
    let rest: Vec<Record> = records.by_ref().take(N).collect();
    rest.try_into().map_err(|rest: Vec<Record>| {
        first.error(format!(
            "{} more line(s) belong to this record, the section has {}",
            N,
            rest.len()
        ))
    })
}

/// What a file begins with.
pub(super) struct Header {
    pub(super) version: i64,
    base_mva: f64,
    titles: [String; 2],
}

impl Header {
    /// From the first record: IC, SBASE and REV.
    pub(super) fn of(first: &Record, titles: [String; 2]) -> Result<Self, PsseError> {
        let not_raw = |why: &str| PsseError::NotRaw(why.to_string());
        let value = |i: usize| first.maybe(i).ok().flatten();
        let change = value(0).ok_or_else(|| not_raw("its first record is no header"))?;
        let base_mva = value(1)
            .filter(|&v| v > 0.0)
            .ok_or_else(|| not_raw("its first record has no system base"))?;
        let version = match value(2) {
            Some(v) if v.fract() == 0.0 && v > 0.0 => v as i64,
            // Before version 31 the header has no version.
            _ => return Err(PsseError::Version("30 or older".into())),
        };
        if ![32, 33, 35].contains(&version) {
            return Err(PsseError::Version(version.to_string()));
        }
        if change != 0.0 {
            return Err(PsseError::Unsupported(
                "the file adds to a case that is already loaded (IC is not 0), and is no case of \
                 its own"
                    .into(),
            ));
        }
        Ok(Self {
            version,
            base_mva,
            titles,
        })
    }
}

/// Names are not always UTF-8; the rest is ASCII either way.
pub(super) fn decoded(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.trim_start_matches('\u{feff}').to_string(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

pub fn parse(bytes: &[u8]) -> Result<Case, PsseError> {
    let text = decoded(bytes);
    // By the content, not the name: no `.raw` file begins with a brace.
    let (header, reader) = if text.trim_start().starts_with('{') {
        rawx::read(&text)?
    } else {
        lines(&text)?
    };
    case(header, reader)
}

/// The lines of `text` that are not comments, by their number.
fn data_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line))
        .filter(|(_, line)| !line.trim_start().starts_with("@!"))
}

fn record(line: usize, section: &'static str, text: &str) -> Record {
    Record {
        line,
        section,
        columns: None,
        fields: split(text),
        more: Vec::new(),
    }
}

fn reader<'a>(lines: impl Iterator<Item = (usize, &'a str)>) -> Reader {
    let records: Vec<Record> = lines
        .map(|(line, text)| record(line, "", text))
        .filter(|r| !r.fields.is_empty())
        .collect();
    Reader::Lines {
        records: records.into_iter(),
        ended: false,
    }
}

/// The first record of a `.seq` file, which has no titles, and the others.
pub(super) fn sequence_lines(bytes: &[u8]) -> Result<(Record, Reader), PsseError> {
    let text = decoded(bytes);
    let mut lines = data_lines(&text);
    let (line, first) = lines
        .by_ref()
        .find(|(_, line)| !line.trim().is_empty())
        .ok_or_else(|| PsseError::NotSeq("it is empty".into()))?;
    Ok((record(line, "header", first), reader(lines)))
}

/// The header and the records of a `.raw` file.
fn lines(text: &str) -> Result<(Header, Reader), PsseError> {
    let mut lines = data_lines(text);
    let (line, first) = lines
        .by_ref()
        .find(|(_, line)| !line.trim().is_empty())
        .ok_or_else(|| PsseError::NotRaw("it is empty".into()))?;
    let header = record(line, "header", first);
    let mut header = Header::of(&header, Default::default())?;
    let mut title = || {
        lines
            .next()
            .map(|(_, line)| line.trim().to_string())
            .unwrap_or_default()
    };
    header.titles = [title(), title()];

    let reader = reader(lines);
    Ok((header, reader))
}

fn case(header: Header, mut reader: Reader) -> Result<Case, PsseError> {
    let Header {
        version,
        base_mva,
        titles,
    } = header;
    let new = version >= 35;
    let mut case = Case {
        version,
        base_mva,
        titles,
        ..Case::default()
    };
    if new {
        // Solver settings and names of the rating sets.
        reader.section("system-wide");
    }
    for r in reader.section("bus") {
        case.buses.push(bus(&r)?);
    }
    for r in reader.section("load") {
        case.loads.push(load(&r, new)?);
    }
    for r in reader.section("fixed shunt") {
        case.fixed_shunts.push(FixedShunt {
            bus: r.own_bus(0)?,
            id: r.id(1),
            on: r.int(2, 1)? != 0,
            g: r.num(3, 0.0)?,
            b: r.num(4, 0.0)?,
        });
    }
    for r in reader.section("generator") {
        case.machines.push(machine(&r, new, base_mva)?);
    }
    for r in reader.section("branch") {
        case.branches.push(branch(&r, new)?);
    }
    if new {
        for r in reader.section("system switching device") {
            case.switches.push(Switch {
                from: r.own_bus(0)?,
                to: r.own_bus(1)?,
                id: r.id(2),
                closed: r.int(16, 1)? != 0,
                normally_closed: r.int(17, 1)? != 0,
                kind: r.int(19, 2)?,
                name: r.text(20),
            });
        }
    }
    let mut records = reader.section("transformer").into_iter();
    while let Some(first) = records.next() {
        case.transformers
            .push(transformer(&first, &mut records, new, base_mva)?);
    }
    for r in reader.section("area") {
        case.areas.push(Area {
            number: r.int(0, 0)?,
            export: r.num(2, 0.0)?,
            tolerance: r.num(3, 10.0)?,
            name: r.text(4),
        });
    }
    let mut records = reader.section("two-terminal DC").into_iter();
    while let Some(first) = records.next() {
        case.dc_lines.push(dc_line(&first, &mut records, new)?);
    }

    let mut unread = |what: &'static str, rows: Vec<SourceRecord>| {
        if !rows.is_empty() {
            case.unread.push((what, rows));
        }
    };
    let mut records = reader.section("VSC DC line").into_iter();
    while let Some(first) = records.next() {
        let [one, two] = following::<2>(&first, &mut records)?;
        case.vsc_lines.push(VscLine {
            name: first.text(0),
            on: first.int(1, 1)? != 0,
            resistance: first.num(2, 0.0)?,
            converters: [voltage_source(&one, new)?, voltage_source(&two, new)?],
            rows: line_rows("vscdc", &rawx::VSC, [&first, &one, &two], new),
        });
    }
    let mut records = reader.section("impedance correction").into_iter();
    while let Some(first) = records.next() {
        let table = correction(&first, &mut records, new)?;
        case.corrections.insert(first.int(0, 0)?, table);
    }
    let mut records = reader.section("multi-terminal DC").into_iter();
    while let Some(first) = records.next() {
        case.multi_terminals
            .push(multi_terminal(&first, &mut records)?);
    }
    unread(
        "multi-section line grouping(s)",
        rows(
            "msline",
            3,
            &MULTI_SECTION,
            &reader.section("multi-section line"),
        ),
    );
    let zones = reader.section("zone");
    unread(
        "zone name(s)",
        rows("zone", 1, &["izone", "zoname"], &zones),
    );
    unread(
        "transfer(s) between areas",
        rows(
            "iatrans",
            3,
            &["arfrom", "arto", "trid", "ptran"],
            &reader.section("inter-area transfer"),
        ),
    );
    let names = reader.section("owner");
    unread(
        "owner name(s)",
        rows("owner", 1, &["iowner", "owname"], &names),
    );
    for r in reader.section("FACTS device") {
        case.facts.push(Facts {
            name: r.text(0),
            bus: r.own_bus(1)?,
            to: r.bus(2)?,
            mode: r.int(3, 1)?,
            vset: r.num(6, 1.0)?,
            shunt: r.num(7, 9999.0)?,
            controlled: r.bus(19)?,
            row: r.named(&columns_of(&FACTS, new)),
        });
    }
    for r in reader.section("switched shunt") {
        case.switched_shunts.push(switched_shunt(&r, new)?);
    }
    let gne = reader.section("GNE device");
    unread("GNE device(s)", gne_devices(&gne));
    for r in reader.section("induction machine") {
        case.induction.push(induction(&r, base_mva)?);
    }
    if new {
        substations(&mut reader, &mut case)?;
    }

    if let Reader::Tables { unknown, .. } = reader
        && !unknown.is_empty()
    {
        (case.unread).push(("row(s) of tables that are not known", unknown));
    }

    if case.buses.is_empty() {
        return Err(PsseError::Unsupported("the file has no buses".into()));
    }
    Ok(case)
}

/// The columns of rows that are kept, as `.rawx` names them.
pub(super) const FACTS: [&str; 22] = [
    "name", "ibus", "jbus", "mode", "pdes", "qdes", "vset", "shmx", "trmx", "vtmn", "vtmx", "vsmx",
    "imx", "linx", "rmpct", "owner", "set1", "set2", "vsref", "fcreg", "nreg", "mname",
];
pub(super) const SWITCHED_SHUNT: [&str; 36] = [
    "ibus", "shntid", "modsw", "adjm", "stat", "vswhi", "vswlo", "swreg", "nreg", "rmpct",
    "rmidnt", "binit", "s1", "n1", "b1", "s2", "n2", "b2", "s3", "n3", "b3", "s4", "n4", "b4",
    "s5", "n5", "b5", "s6", "n6", "b6", "s7", "n7", "b7", "s8", "n8", "b8",
];
pub(super) const INDUCTION: [&str; 27] = [
    "ibus", "imid", "stat", "sc|scode", "dc|dcode", "area", "zone", "owner", "tc|tcode",
    "bc|bcode", "mbase", "ratekv", "pcode", "pset", "hconst", "aconst", "bconst", "dconst",
    "econst", "ra", "xa", "xm", "r1", "x1", "r2", "x2", "x3",
];
const MULTI_SECTION: [&str; 13] = [
    "ibus", "jbus", "mslid", "met", "dum1", "dum2", "dum3", "dum4", "dum5", "dum6", "dum7", "dum8",
    "dum9",
];

/// `columns` of a `.raw` file: before version 35 without the nodes, a switched
/// shunt's identifier and the status of its blocks. Named by version 35's
/// columns, those after a missing one would get their neighbour's name.
fn columns_of<'a>(columns: &[&'a str], new: bool) -> Vec<&'a str> {
    let added = |name: &str| {
        let block = name.strip_prefix('s');
        let status = block.is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
        let node = name.starts_with("nreg") || matches!(name, "ndr" | "ndi");
        node || name == "shntid" || status
    };
    let of = columns.iter().copied();
    of.filter(|name| new || !added(name)).collect()
}

/// The rows of a line that has several, each by its own columns.
fn line_rows<const N: usize>(
    table: &str,
    columns: &[&[&str]; N],
    records: [&Record; N],
    new: bool,
) -> Vec<SourceRecord> {
    let key = records[0].text(0);
    let parts = columns.iter().zip(records);
    parts
        .map(|(columns, r)| SourceRecord::new(table, &key, r.named(&columns_of(columns, new))))
        .collect()
}

fn bus(r: &Record) -> Result<Bus, PsseError> {
    Ok(Bus {
        number: r.own_bus(0)?,
        name: r.text(1),
        base_kv: r.num(2, 0.0)?,
        kind: r.int(3, 1)?,
        area: r.int(4, 1)?,
        zone: r.int(5, 1)?,
        vm: r.num(7, 1.0)?,
        va: r.num(8, 0.0)?,
        normal: [r.maybe(9)?, r.maybe(10)?],
        emergency: [r.maybe(11)?, r.maybe(12)?],
    })
}

fn load(r: &Record, new: bool) -> Result<Load, PsseError> {
    let pair = |i: usize| Ok([r.num(i, 0.0)?, r.num(i + 1, 0.0)?]);
    Ok(Load {
        bus: r.own_bus(0)?,
        id: r.id(1),
        on: r.int(2, 1)? != 0,
        power: pair(5)?,
        current: pair(7)?,
        admittance: pair(9)?,
        generation: if new { pair(14)? } else { [0.0; 2] },
        generation_on: new && r.int(16, 0)? != 0,
    })
}

fn induction(r: &Record, base_mva: f64) -> Result<InductionMachine, PsseError> {
    Ok(InductionMachine {
        bus: r.own_bus(0)?,
        id: r.id(1),
        on: r.int(2, 1)? != 0,
        apparent: r.int(9, 1)? == 2,
        mbase: r.num(10, base_mva)?,
        rated_kv: r.num(11, 0.0)?,
        electrical: r.int(12, 1)? == 2,
        set: r.num(13, 0.0)?,
        ra: r.num(19, 0.0)?,
        xa: r.num(20, 0.0)?,
        xm: r.num(21, 2.5)?,
        r1: r.num(22, 999.0)?,
        x1: r.num(23, 999.0)?,
        r2: r.num(24, 999.0)?,
        x2: r.num(25, 999.0)?,
        x3: r.num(26, 0.0)?,
        row: r.named(&INDUCTION),
    })
}

fn machine(r: &Record, new: bool, base_mva: f64) -> Result<Machine, PsseError> {
    // Version 35 has NREG after IREG and BASLOD after PB.
    let at = |i: usize| if new && i >= 8 { i + 1 } else { i };
    let after = if new { 28 } else { 26 };
    Ok(Machine {
        bus: r.own_bus(0)?,
        id: r.id(1),
        pg: r.num(2, 0.0)?,
        qg: r.num(3, 0.0)?,
        qt: r.num(4, 9999.0)?,
        qb: r.num(5, -9999.0)?,
        vs: r.num(6, 1.0)?,
        ireg: r.bus(7)?,
        mbase: r.num(at(8), base_mva)?,
        source: Some([r.num(at(9), 0.0)?, r.num(at(10), 1.0)?]).filter(|z| *z != [0.0, 1.0]),
        xtran: [r.num(at(11), 0.0)?, r.num(at(12), 0.0)?],
        on: r.int(at(14), 1)? != 0,
        rmpct: r.num(at(15), 100.0)?,
        pt: r.num(at(16), 9999.0)?,
        pb: r.num(at(17), -9999.0)?,
        wmod: r.int(after, 0)?,
        gtap: r.num(at(13), 1.0)?,
        owners: owners(r, if new { 20 } else { 18 }),
    })
}

fn branch(r: &Record, new: bool) -> Result<Branch, PsseError> {
    // Version 35 has a name before the ratings, and twelve of them, not three.
    let (rates, rest) = if new { (7, 19) } else { (6, 9) };
    Ok(Branch {
        from: r.own_bus(0)?,
        to: r.own_bus(1)?,
        id: r.id(2),
        r: r.num(3, 0.0)?,
        x: r.num(4, 0.0)?,
        b: r.num(5, 0.0)?,
        name: if new { r.text(6) } else { String::new() },
        rates: three(r, rates)?,
        end_shunts: [
            [r.num(rest, 0.0)?, r.num(rest + 1, 0.0)?],
            [r.num(rest + 2, 0.0)?, r.num(rest + 3, 0.0)?],
        ],
        on: r.int(rest + 4, 1)? != 0,
        owners: owners(r, rest + 7),
    })
}

fn three(r: &Record, at: usize) -> Result<[f64; 3], PsseError> {
    Ok([r.num(at, 0.0)?, r.num(at + 1, 0.0)?, r.num(at + 2, 0.0)?])
}

fn transformer(
    first: &Record,
    records: &mut std::vec::IntoIter<Record>,
    new: bool,
    base_mva: f64,
) -> Result<Transformer, PsseError> {
    let buses = [first.own_bus(0)?, first.own_bus(1)?, first.bus(2)?];
    let [z] = following::<1>(first, records)?;
    let code = |i: usize, highest: i64, name: &str| {
        let code = first.int(i, 1)?;
        if (1..=highest).contains(&code) {
            Ok(code)
        } else {
            Err(first.error(format!("{name} is {code}, not 1 to {highest}")))
        }
    };
    let pair = |at: usize| -> Result<[f64; 3], PsseError> {
        Ok([
            z.num(at, 0.0)?,
            z.num(at + 1, 0.0)?,
            z.num(at + 2, base_mva)?,
        ])
    };
    let (impedance, windings) = if buses[2] == 0 {
        let [one, two] = following::<2>(first, records)?;
        (
            vec![pair(0)?],
            vec![winding(&one, buses[0], new)?, winding(&two, buses[1], new)?],
        )
    } else {
        let w = following::<3>(first, records)?;
        (
            vec![pair(0)?, pair(3)?, pair(6)?],
            w.iter()
                .zip(buses)
                .map(|(r, bus)| winding(r, bus, new))
                .collect::<Result<_, _>>()?,
        )
    };
    Ok(Transformer {
        place: first.place(),
        id: first.id(3),
        cw: code(4, 3, "CW")?,
        cz: code(5, 3, "CZ")?,
        cm: code(6, 2, "CM")?,
        mag: [first.num(7, 0.0)?, first.num(8, 0.0)?],
        name: first.text(10),
        status: first.int(11, 1)?,
        impedance,
        windings,
        owners: owners(first, 12),
    })
}

fn winding(r: &Record, bus: u64, new: bool) -> Result<Winding, PsseError> {
    // Version 35 has twelve ratings, not three, and a node after the
    // controlled bus.
    let control = if new { 15 } else { 6 };
    let range = if new { 18 } else { 8 };
    Ok(Winding {
        bus,
        // A ratio of 0 stands for "not given", which is 1 per unit; the
        // mapping knows what that is in kV.
        ratio: r.num(0, 0.0)?,
        nominal_kv: r.num(1, 0.0)?,
        angle: r.num(2, 0.0)?,
        rates: three(r, 3)?,
        control: r.int(control, 0)?,
        controlled: r.bus(control + 1)?,
        range: [r.num(range, 1.1)?, r.num(range + 1, 0.9)?],
        band: [r.num(range + 2, 1.1)?, r.num(range + 3, 0.9)?],
        positions: r.int(range + 4, 33)?,
        table: r.int(range + 5, 0)?,
    })
}

/// The columns the converters of two-terminal and multi-terminal lines share.
fn converter(r: &Record) -> Result<Converter, PsseError> {
    Ok(Converter {
        bus: r.own_bus(0)?,
        bridges: r.num(1, 0.0)?,
        angles: [r.num(2, 0.0)?, r.num(3, 0.0)?],
        commutating: [r.num(4, 0.0)?, r.num(5, 0.0)?],
        base_kv: r.num(6, 0.0)?,
        ratio: r.num(7, 1.0)?,
        tap: r.num(8, 1.0)?,
        steps: [r.num(9, 1.5)?, r.num(10, 0.51)?, r.num(11, 0.00625)?],
    })
}

fn voltage_source(r: &Record, new: bool) -> Result<VoltageSourceConverter, PsseError> {
    Ok(VoltageSourceConverter {
        bus: r.own_bus(0)?,
        kind: r.int(1, 0)?,
        mode: r.int(2, 1)?,
        dc_setting: r.num(3, 0.0)?,
        ac_setting: r.num(4, 1.0)?,
        losses: [r.num(5, 0.0)?, r.num(6, 0.0)?, r.num(7, 0.0)?],
        rating: r.num(8, 0.0)?,
        q_limits: [r.num(11, 9999.0)?, r.num(12, -9999.0)?],
        controlled: r.bus(13)?,
        // Version 35 has a node after the controlled bus.
        share: r.num(if new { 15 } else { 14 }, 100.0)?,
    })
}

/// A table begins with its number. Before version 35 it is one line of up to
/// eleven points with real factors; from there on the factors are complex, a
/// line has up to six points, and a point of zeros ends the table.
fn correction(
    first: &Record,
    records: &mut std::vec::IntoIter<Record>,
    new: bool,
) -> Result<Correction, PsseError> {
    let width = if new { 3 } else { 2 };
    let mut out = Correction::new();
    let mut line = first.clone();
    let mut at = 1;
    loop {
        let before = out.len();
        let mut ended = !new;
        while at < line.fields.len() {
            let imaginary = if new { line.num(at + 2, 0.0)? } else { 0.0 };
            let point = (line.num(at, 0.0)?, [line.num(at + 1, 0.0)?, imaginary]);
            at += width;
            if point == (0.0, [0.0; 2]) {
                ended = true;
                break;
            }
            out.push(point);
        }
        if ended || out.len() - before < 6 {
            break;
        }
        let Some(next) = records.next() else { break };
        (line, at) = (next, 0);
    }
    if out.windows(2).any(|p| p[0].0 >= p[1].0) {
        return Err(first.error("the points of the table are not in ascending order"));
    }
    Ok(out)
}

fn multi_terminal(
    first: &Record,
    records: &mut std::vec::IntoIter<Record>,
) -> Result<MultiTerminal, PsseError> {
    let mut rows = |column: usize| -> Result<Vec<Record>, PsseError> {
        let count = first.int(column, 0)?.max(0) as usize;
        let rows: Vec<Record> = records.by_ref().take(count).collect();
        if rows.len() < count {
            return Err(first.error(format!(
                "{count} line(s) of one kind belong to this record, the section has {}",
                rows.len()
            )));
        }
        Ok(rows)
    };
    let (converters, buses, links) = (rows(1)?, rows(2)?, rows(3)?);
    Ok(MultiTerminal {
        name: first.text(0),
        mode: first.int(4, 0)?,
        holder: first.bus(5)?,
        converters: converters
            .iter()
            .map(|r| Ok((converter(r)?, r.num(12, 0.0)?)))
            .collect::<Result<_, PsseError>>()?,
        buses: buses
            .iter()
            .map(|r| {
                Ok(DcBus {
                    number: r.int(0, 0)?,
                    bus: r.bus(1)?,
                    name: r.text(4),
                    second: r.int(5, 0)?,
                })
            })
            .collect::<Result<_, PsseError>>()?,
        links: links
            .iter()
            .map(|r| {
                Ok(DcLink {
                    from: r.int(0, 0)?,
                    to: r.int(1, 0)?,
                    id: r.id(2),
                    resistance: r.num(4, 0.0)?,
                })
            })
            .collect::<Result<_, PsseError>>()?,
        rows: {
            let name = first.text(0);
            let head = SourceRecord::new("ntermdc", &name, first.named(rawx::MULTI_TERMINAL));
            let parts = rawx::MULTI_TERMINAL_PARTS
                .iter()
                .zip([&converters, &buses, &links]);
            let parts = parts.flat_map(|((table, columns), records)| {
                // The last column is the line's name, which a `.raw` file does
                // not repeat.
                let columns = &columns[..columns.len() - 1];
                let name = &name;
                let row = move |r| SourceRecord::new(table, name, Record::named(r, columns));
                records.iter().map(row)
            });
            std::iter::once(head).chain(parts).collect()
        },
    })
}

fn dc_line(
    first: &Record,
    records: &mut std::vec::IntoIter<Record>,
    new: bool,
) -> Result<DcLine, PsseError> {
    let [rectifier, inverter] = following::<2>(first, records)?;
    Ok(DcLine {
        name: first.text(0),
        mode: first.int(1, 0)?,
        resistance: first.num(2, 0.0)?,
        setting: first.num(3, 0.0)?,
        voltage: first.num(4, 0.0)?,
        compounding: first.num(6, 0.0)?,
        rectifier: converter(&rectifier)?,
        inverter: converter(&inverter)?,
        rows: line_rows(
            "twotermdc",
            &rawx::TWO_TERMINAL,
            [first, &rectifier, &inverter],
            new,
        ),
    })
}

fn switched_shunt(r: &Record, new: bool) -> Result<SwitchedShunt, PsseError> {
    // Version 35 has an identifier after the bus, a node after the controlled
    // one, and a status before each block.
    let (shift, band, controlled, initial, first, width) = if new {
        (1, 5, 7, 11, 12, 3)
    } else {
        (0, 4, 6, 9, 10, 2)
    };
    let mut blocks = Vec::new();
    for k in 0..8 {
        let at = first + k * width;
        let (status, at) = if new {
            (r.int(at, 1)?, at + 1)
        } else {
            (1, at)
        };
        let (n, b) = (r.int(at, 0)?, r.num(at + 1, 0.0)?);
        if status != 0 && n > 0 && b != 0.0 {
            blocks.push((n, b));
        }
    }
    Ok(SwitchedShunt {
        bus: r.own_bus(0)?,
        id: if new { r.id(1) } else { "1".into() },
        mode: r.int(1 + shift, 1)?,
        any_order: r.int(2 + shift, 0)? == 1,
        on: r.int(3 + shift, 1)? != 0,
        band: [r.num(band, 1.0)?, r.num(band + 1, 1.0)?],
        controlled: r.bus(controlled)?,
        initial: r.num(initial, 0.0)?,
        blocks,
        row: r.named(&columns_of(&SWITCHED_SHUNT, new)),
    })
}

/// The substations: for each a record, then its nodes, its switching devices
/// and its terminals, each list ended by a `0`. A `0` where a substation would
/// begin ends them all.
fn substations(reader: &mut Reader, case: &mut Case) -> Result<(), PsseError> {
    loop {
        let mut nodes = reader.section("substation").into_iter();
        let Some(head) = nodes.next() else {
            return Ok(());
        };
        let place = [head.num(2, 0.0)?, head.num(3, 0.0)?];
        let number = head.int(0, 0)?;
        let mut inside = Vec::new();
        let row = |table: &str, key: usize, columns: &[&str], r: &Record| {
            let mut fields = r.named(columns);
            // A `.raw` file has them below the substation, without its number.
            fields.retain(|(name, _)| name != "isub");
            fields.insert(0, ("isub".into(), Value::Number(number as f64)));
            SourceRecord::new(table, format!("{number}: {}", key_of(r, key)), fields)
        };
        let mut buses = Vec::new();
        let mut count = 0;
        for node in nodes {
            count += 1;
            let bus = node.bus(2)?;
            inside.push((bus, row("subnode", 1, rawx::NODE, &node)));
            if bus != 0 && !buses.contains(&bus) {
                buses.push(bus);
            }
        }
        let switches = reader.section("substation switching device");
        for r in &switches {
            inside.push((0, row("subswd", 3, rawx::NODE_SWITCH, r)));
        }
        reader.section("substation terminal");
        case.substations.push(Substation {
            number,
            name: head.text(1),
            buses,
            nodes: count,
            switches: switches.len(),
            place: Some(place).filter(|p| *p != [0.0; 2]),
            inside,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(line: &str) -> Vec<String> {
        split(line).into_iter().map(|f| f.text).collect()
    }

    #[test]
    fn commas_blanks_or_both_separate_values() {
        assert_eq!(values("1,2 ,  3"), ["1", "2", "3"]);
        assert_eq!(values(" 1  2\t3"), ["1", "2", "3"]);
        // IEEE 39's machines miss one comma.
        assert_eq!(values("0.0,  1.0    0.5, 2"), ["0.0", "1.0", "0.5", "2"]);
    }

    #[test]
    fn two_commas_mean_the_default() {
        assert_eq!(values("1,,3"), ["1", "", "3"]);
        assert_eq!(values(",2"), ["", "2"]);
        assert_eq!(values("1, , ,4"), ["1", "", "", "4"]);
    }

    #[test]
    fn quotes_hold_separators_and_a_slash_ends_the_line() {
        assert_eq!(values("1,'A, B/C ',2 / a, comment"), ["1", "A, B/C ", "2"]);
        assert_eq!(values("RATING, 1, \"RATE'1\""), ["RATING", "1", "RATE'1"]);
    }

    #[test]
    fn fortran_numbers() {
        assert_eq!(number(".5"), Some(0.5));
        assert_eq!(number("1.5D-2"), Some(0.015));
        assert_eq!(number("-."), Some(0.0));
        assert_eq!(number("9999."), Some(9999.0));
        assert_eq!(number("nan"), None);
        assert_eq!(number("inf"), None);
        assert_eq!(number("R"), None);
    }
}
