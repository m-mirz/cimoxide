//! Reading a PSS/E `.rawx` file: the data of version 35 as JSON.
//!
//! `network` has a table for each kind of equipment, with the names of its
//! columns in `fields` and its rows in `data`. A table may leave out columns
//! and have them in any order; one that is left out has its default, as `null`
//! has. Here the rows become the records a `.raw` file of version 35 has, so
//! that what follows, the defaults among it, is the same for both.
//!
//! What a `.raw` file writes as several records that belong together is a
//! single row here (transformers, DC lines), or rows of tables of their own
//! that name what they belong to (multi-terminal DC lines, substations, the
//! points of an impedance correction table).

use std::collections::{HashMap, VecDeque};

use serde_json::{Map, Value};

use super::parse::{FACTS, Field, Header, INDUCTION, PsseError, Reader, Record, SWITCHED_SHUNT};
use crate::source::{self, Fields, SourceRecord};

/// Tables of one kind of record each: the section in a `.raw` file and the
/// columns there, in their order. `|` separates names of the same column.
const PLAIN: [(&str, &str, &[&str]); 16] = [
    (
        "bus",
        "bus",
        &[
            "ibus", "name", "baskv", "ide", "area", "zone", "owner", "vm", "va", "nvhi", "nvlo",
            "evhi", "evlo",
        ],
    ),
    (
        "load",
        "load",
        &[
            "ibus",
            "loadid",
            "stat",
            "area",
            "zone",
            "pl",
            "ql",
            "ip",
            "iq",
            "yp",
            "yq",
            "owner",
            "scale",
            "intrpt",
            "dgenp",
            "dgenq",
            "dgenm|dgenf",
            "loadtype",
        ],
    ),
    (
        "fixshunt",
        "fixed shunt",
        &["ibus", "shntid", "stat", "gl", "bl"],
    ),
    (
        "generator",
        "generator",
        &[
            "ibus", "machid", "pg", "qg", "qt", "qb", "vs", "ireg", "nreg", "mbase", "zr", "zx",
            "rt", "xt", "gtap", "stat", "rmpct", "pt", "pb", "baslod", "o1", "f1", "o2", "f2",
            "o3", "f3", "o4", "f4", "wmod", "wpf",
        ],
    ),
    (
        "acline",
        "branch",
        &[
            "ibus", "jbus", "ckt", "rpu", "xpu", "bpu", "name", "rate1", "rate2", "rate3", "rate4",
            "rate5", "rate6", "rate7", "rate8", "rate9", "rate10", "rate11", "rate12", "gi", "bi",
            "gj", "bj", "stat", "met", "len", "o1", "f1", "o2", "f2", "o3", "f3", "o4", "f4",
        ],
    ),
    (
        "sysswd",
        "system switching device",
        &[
            "ibus", "jbus", "ckt", "xpu", "rate1", "rate2", "rate3", "rate4", "rate5", "rate6",
            "rate7", "rate8", "rate9", "rate10", "rate11", "rate12", "stat", "nstat", "met",
            "stype", "name",
        ],
    ),
    ("area", "area", &["iarea", "isw", "pdes", "ptol", "arname"]),
    ("msline", "multi-section line", &["ibus", "jbus", "mslid"]),
    ("zone", "zone", &["izone", "zoname"]),
    (
        "iatrans",
        "inter-area transfer",
        &["arfrom", "arto", "trid", "ptran"],
    ),
    (
        "iatransfer",
        "inter-area transfer",
        &["arfrom", "arto", "trid", "ptran"],
    ),
    ("owner", "owner", &["iowner", "owname"]),
    ("facts", "FACTS device", &FACTS),
    ("swshunt", "switched shunt", &SWITCHED_SHUNT),
    ("gne", "GNE device", &["name", "model", "nterm"]),
    ("indmach", "induction machine", &INDUCTION),
];

const TRANSFORMER: [&[&str]; 5] = [
    &[
        "ibus", "jbus", "kbus", "ckt", "cw", "cz", "cm", "mag1", "mag2", "nmet", "name", "stat",
        "o1", "f1", "o2", "f2", "o3", "f3", "o4", "f4",
    ],
    &[
        "r1_2", "x1_2", "sbase1_2", "r2_3", "x2_3", "sbase2_3", "r3_1", "x3_1", "sbase3_1",
    ],
    &[
        "windv1",
        "nomv1",
        "ang1",
        "wdg1rate1",
        "wdg1rate2",
        "wdg1rate3",
        "wdg1rate4",
        "wdg1rate5",
        "wdg1rate6",
        "wdg1rate7",
        "wdg1rate8",
        "wdg1rate9",
        "wdg1rate10",
        "wdg1rate11",
        "wdg1rate12",
        "cod1",
        "cont1",
        "node1",
        "rma1",
        "rmi1",
        "vma1",
        "vmi1",
        "ntp1",
        "tab1",
    ],
    &[
        "windv2",
        "nomv2",
        "ang2",
        "wdg2rate1",
        "wdg2rate2",
        "wdg2rate3",
        "wdg2rate4",
        "wdg2rate5",
        "wdg2rate6",
        "wdg2rate7",
        "wdg2rate8",
        "wdg2rate9",
        "wdg2rate10",
        "wdg2rate11",
        "wdg2rate12",
        "cod2",
        "cont2",
        "node2",
        "rma2",
        "rmi2",
        "vma2",
        "vmi2",
        "ntp2",
        "tab2",
    ],
    &[
        "windv3",
        "nomv3",
        "ang3",
        "wdg3rate1",
        "wdg3rate2",
        "wdg3rate3",
        "wdg3rate4",
        "wdg3rate5",
        "wdg3rate6",
        "wdg3rate7",
        "wdg3rate8",
        "wdg3rate9",
        "wdg3rate10",
        "wdg3rate11",
        "wdg3rate12",
        "cod3",
        "cont3",
        "node3",
        "rma3",
        "rmi3",
        "vma3",
        "vmi3",
        "ntp3",
        "tab3",
    ],
];

pub(super) const TWO_TERMINAL: [&[&str]; 3] = [
    &[
        "name", "mdc", "rdc", "setvl", "vschd", "vcmod", "rcomp", "delti", "met", "dcvmin",
        "cccitmx", "cccacc",
    ],
    &[
        "ipr", "nbr", "anmxr", "anmnr", "rcr", "xcr", "ebasr", "trr", "tapr", "tmxr", "tmnr",
        "stpr", "icr", "ndr", "ifr", "itr", "idr", "xcapr",
    ],
    &[
        "ipi", "nbi", "anmxi", "anmni", "rci", "xci", "ebasi", "tri", "tapi", "tmxi", "tmni",
        "stpi", "ici", "ndi", "ifi", "iti", "idi", "xcapi",
    ],
];

pub(super) const VSC: [&[&str]; 3] = [
    &[
        "name", "mdc", "rdc", "o1", "f1", "o2", "f2", "o3", "f3", "o4", "f4",
    ],
    &[
        "ibus1", "type1", "mode1", "dcset1", "acset1", "aloss1", "bloss1", "minloss1", "smax1",
        "imax1", "pwf1", "maxq1", "minq1", "vsreg1", "nreg1", "rmpct1",
    ],
    &[
        "ibus2", "type2", "mode2", "dcset2", "acset2", "aloss2", "bloss2", "minloss2", "smax2",
        "imax2", "pwf2", "maxq2", "minq2", "vsreg2", "nreg2", "rmpct2",
    ],
];

const CORRECTION: &[&str] = &["itable", "tap", "refact", "imfact"];

pub(super) const MULTI_TERMINAL: &[&str] = &[
    "name", "nconv", "ndcbs", "ndcln", "mdc", "vconv", "vcmod", "vconvn",
];
/// The tables of a multi-terminal line's converters, DC buses and DC links.
/// The last column is the line each belongs to.
pub(super) const MULTI_TERMINAL_PARTS: [(&str, &[&str]); 3] = [
    (
        "ntermdcconv",
        &[
            "ib", "n|nbrdg", "angmx", "angmn", "rc", "xc", "ebas", "tr", "tap", "tpmx", "tpmn",
            "tstp", "setvl", "dcpf", "marg", "cnvcod", "name",
        ],
    ),
    (
        "ntermdcbus",
        &[
            "idc", "ib", "area", "zone", "dcname", "idc2", "rgrnd", "owner", "name",
        ],
    ),
    (
        "ntermdclink",
        &["idc", "jdc", "dcckt", "met", "rdc", "ldc", "name"],
    ),
];

const SUBSTATION: &[&str] = &["isub", "name", "lati", "long"];
/// The last column is the substation each belongs to.
pub(super) const NODE: &[&str] = &["inode", "name", "ibus", "stat", "vm", "va", "isub"];
pub(super) const NODE_SWITCH: &[&str] = &[
    "inode", "jnode", "swdid", "name", "type", "stat", "nstat", "xpu", "rate1", "rate2", "rate3",
    "isub",
];

/// Tables with nothing a conversion needs: the solver's settings, the names of
/// the rating sets, and which node of a substation a device is at.
const PASSED_OVER: [&str; 9] = [
    "caseid", "general", "gauss", "newton", "adjust", "tysl", "solver", "rating", "subterm",
];

/// Sections nothing reads any further, whose rows are kept with every column.
const KEPT: [&str; 5] = [
    "multi-section line",
    "zone",
    "inter-area transfer",
    "owner",
    "GNE device",
];

/// One table of the file.
struct Table<'a> {
    section: &'static str,
    /// The place of each column in a row.
    at: HashMap<String, usize>,
    rows: Vec<&'a [Value]>,
}

impl<'a> Table<'a> {
    /// The table `name`, empty if the file does not have it.
    fn of(
        network: &'a Map<String, Value>,
        name: &str,
        section: &'static str,
    ) -> Result<Self, PsseError> {
        let bad =
            |why: String| PsseError::Unsupported(format!("the table {name} of the network {why}"));
        let mut out = Self {
            section,
            at: HashMap::new(),
            rows: Vec::new(),
        };
        let Some(table) = network.get(name).filter(|t| !t.is_null()) else {
            return Ok(out);
        };
        let list = |key: &str| match table.get(key) {
            None | Some(Value::Null) => Ok(&[][..]),
            Some(Value::Array(list)) => Ok(&list[..]),
            Some(_) => Err(bad(format!("has no list as its {key}"))),
        };
        let data = list("data")?;
        // A table of a single row may have it without the list around it.
        let single = data.first().is_some_and(|first| !first.is_array());
        let rows = if single { &[][..] } else { data };
        if single {
            out.rows.push(data);
        }
        for row in rows {
            let row = row
                .as_array()
                .ok_or_else(|| bad(format!("has {row} for a row")))?;
            out.rows.push(row);
        }
        let fields = list("fields")?;
        // How many values a row has beyond the columns named.
        let more = (out.rows.first()).map_or(0, |row| row.len().saturating_sub(fields.len()));
        let mut width = 0;
        for field in fields {
            let field = field
                .as_str()
                .ok_or_else(|| bad(format!("has a column named {field}")))?;
            let field = field.trim().to_ascii_lowercase();
            if field == "rsetnam" {
                // One name for the ratings, however many there are.
                for k in 0..=more {
                    out.at.insert(format!("rate{}", k + 1), width + k);
                }
                width += more;
            } else {
                out.at.insert(field, width);
            }
            width += 1;
        }
        for (k, row) in out.rows.iter().enumerate() {
            if row.len() > width {
                return Err(bad(format!(
                    "has {} value(s) in row {} and {} column(s)",
                    row.len(),
                    k + 1,
                    width
                )));
            }
        }
        Ok(out)
    }

    /// The values given in row `k` but those of `columns`, by their columns.
    fn row(&self, k: usize, columns: &[&str]) -> Fields {
        let known = |name: &str| columns.iter().any(|c| c.split('|').any(|c| c == name));
        let mut at: Vec<(&String, usize)> = self.at.iter().map(|(name, &i)| (name, i)).collect();
        at.sort_by_key(|(_, i)| *i);
        at.into_iter()
            .filter(|(name, _)| !known(name))
            .filter_map(|(name, i)| {
                let value = match self.rows[k].get(i)? {
                    Value::Null => return None,
                    Value::Number(v) => source::Value::Number(v.as_f64()?),
                    Value::String(text) => source::Value::Text(text.clone()),
                    other => source::Value::Text(other.to_string()),
                };
                Some((name.clone(), value))
            })
            .collect()
    }

    /// The values of `columns` in row `k`, as a record.
    fn record(&self, k: usize, columns: &'static [&'static str]) -> Result<Record, PsseError> {
        let mut out = Record {
            line: k + 1,
            section: self.section,
            columns: Some(columns),
            fields: Vec::with_capacity(columns.len()),
            more: if KEPT.contains(&self.section) {
                self.row(k, columns)
            } else {
                Fields::new()
            },
        };
        for column in columns {
            let value = column
                .split('|')
                .find_map(|name| self.at.get(name))
                .and_then(|&i| self.rows[k].get(i));
            let field = match value {
                None | Some(Value::Null) => Field::default(),
                Some(Value::String(text)) => Field {
                    text: text.clone(),
                    quoted: true,
                },
                Some(Value::Number(v)) => Field {
                    text: v.to_string(),
                    quoted: false,
                },
                Some(other) => {
                    return Err(out.error(format!("column {column} is no value: {other}")));
                }
            };
            out.fields.push(field);
        }
        Ok(out)
    }

    fn records(&self, columns: &'static [&'static str]) -> Result<Vec<Record>, PsseError> {
        (0..self.rows.len())
            .map(|k| self.record(k, columns))
            .collect()
    }

    /// The records by what they belong to, which the last column says.
    fn by_owner(
        &self,
        columns: &'static [&'static str],
    ) -> Result<HashMap<String, Vec<Record>>, PsseError> {
        let mut out: HashMap<String, Vec<Record>> = HashMap::new();
        for r in self.records(columns)? {
            out.entry(r.text(columns.len() - 1)).or_default().push(r);
        }
        Ok(out)
    }
}

/// What a file begins with, and its records.
pub(super) fn read(text: &str) -> Result<(Header, Reader), PsseError> {
    let not_raw = |why: String| PsseError::NotRaw(why);
    let file: Value =
        serde_json::from_str(text).map_err(|e| not_raw(format!("it is no JSON: {e}")))?;
    let network = file
        .get("network")
        .and_then(Value::as_object)
        .ok_or_else(|| not_raw("it is JSON without a network".into()))?;

    const HEADER: &[&str] = &["ic", "sbase", "rev", "title1", "title2"];
    let case = Table::of(network, "caseid", "header")?;
    if case.rows.is_empty() {
        return Err(not_raw("its network has no caseid".into()));
    }
    let mut case = case.record(0, HEADER)?;
    // Left out, it is a case of its own, on 100 MVA.
    for (i, default) in ["0", "100"].into_iter().enumerate() {
        if case.text(i).is_empty() {
            case.fields[i].text = default.into();
        }
    }
    let header = Header::of(&case, [case.text(3), case.text(4)])?;
    if header.version != 35 {
        return Err(PsseError::Version(format!("{} as JSON", header.version)));
    }

    let mut sections: HashMap<&'static str, VecDeque<Vec<Record>>> = HashMap::new();
    let mut known: Vec<&str> = PASSED_OVER.to_vec();
    for (name, section, columns) in PLAIN {
        known.push(name);
        let records = Table::of(network, name, section)?.records(columns)?;
        // Two names of one table: only one of them is there.
        if !records.is_empty() {
            sections.entry(section).or_default().push_back(records);
        }
    }

    // A row that is several records.
    let mut wide = |name, section, parts: &[&'static [&'static str]]| {
        known.push(name);
        let table = Table::of(network, name, section)?;
        let mut records = Vec::new();
        for k in 0..table.rows.len() {
            let first = table.record(k, parts[0])?;
            // A transformer without a third bus has no third winding.
            let two = section == "transformer" && first.bus(2)? == 0;
            records.push(first);
            for columns in &parts[1..parts.len() - usize::from(two)] {
                records.push(table.record(k, columns)?);
            }
        }
        sections.entry(section).or_default().push_back(records);
        Ok::<(), PsseError>(())
    };
    wide("transformer", "transformer", &TRANSFORMER)?;
    wide("twotermdc", "two-terminal DC", &TWO_TERMINAL)?;
    wide("vscdc", "VSC DC line", &VSC)?;

    // The points of a table, one after another in a single record.
    known.push("impcor");
    let mut tables: Vec<Record> = Vec::new();
    let mut place: HashMap<String, usize> = HashMap::new();
    for point in Table::of(network, "impcor", "impedance correction")?.records(CORRECTION)? {
        let k = *place.entry(point.text(0)).or_insert_with(|| {
            tables.push(Record {
                fields: point.fields[..1].to_vec(),
                columns: None,
                ..point.clone()
            });
            tables.len() - 1
        });
        tables[k].fields.extend_from_slice(&point.fields[1..]);
    }
    for table in &mut tables {
        // A point of zeros ends it.
        let zero = Field {
            text: "0".into(),
            quoted: false,
        };
        table.fields.extend(vec![zero; 3]);
    }
    sections.insert("impedance correction", VecDeque::from([tables]));

    let section = "multi-terminal DC";
    known.push("ntermdc");
    let mut parts = Vec::new();
    for (name, columns) in MULTI_TERMINAL_PARTS {
        known.push(name);
        parts.push(Table::of(network, name, section)?.by_owner(columns)?);
    }
    let mut records = Vec::new();
    for mut line in Table::of(network, "ntermdc", section)?.records(MULTI_TERMINAL)? {
        let name = line.text(0);
        let of: Vec<_> = (parts.iter_mut())
            .map(|part| part.remove(&name).unwrap_or_default())
            .collect();
        // As many as there are, whatever the line itself says.
        for (k, part) in of.iter().enumerate() {
            line.fields[1 + k] = Field {
                text: part.len().to_string(),
                quoted: false,
            };
        }
        records.push(line);
        records.extend(of.into_iter().flatten());
    }
    sections.insert(section, VecDeque::from([records]));

    known.extend(["sub", "subnode", "subswd"]);
    let mut nodes = Table::of(network, "subnode", "substation")?.by_owner(NODE)?;
    let section = "substation switching device";
    let mut switches = Table::of(network, "subswd", section)?.by_owner(NODE_SWITCH)?;
    for head in Table::of(network, "sub", "substation")?.records(SUBSTATION)? {
        let number = head.text(0);
        let mut records = vec![head];
        records.extend(nodes.remove(&number).unwrap_or_default());
        sections.entry("substation").or_default().push_back(records);
        let switches = switches.remove(&number).unwrap_or_default();
        sections.entry(section).or_default().push_back(switches);
    }

    let mut unknown = Vec::new();
    for name in network.keys().filter(|k| !known.contains(&k.as_str())) {
        let table = Table::of(network, name, "unknown")?;
        let rows = 0..table.rows.len();
        unknown.extend(rows.map(|k| SourceRecord::new(name, k + 1, table.row(k, &[]))));
    }
    Ok((header, Reader::Tables { sections, unknown }))
}
