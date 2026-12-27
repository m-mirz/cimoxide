//! Reading the JSON of pandapower's `to_json`: an object with a table for each
//! kind of element, each a pandas `DataFrame`.
//!
//! The rows of a table are found by their index, which has gaps, and not by their
//! place. A table is JSON *within* a text of the JSON, and some versions have it
//! as an object instead; both are read.
//!
//! Nothing of the file is run: what stands for a Python object, such as a
//! controller, stays the data it is.

use std::collections::HashMap;

use serde_json::{Map, Value as Json};

use crate::source::{Fields, Value};

/// The first version whose tables are called, measured and signed as here.
const FIRST: u32 = 3;

/// Why a pandapower file could not be converted.
#[derive(Debug)]
pub enum PandapowerError {
    /// Some other JSON, or none.
    NotPandapower,
    Json(String),
    /// A file of an older version, which it names.
    Old(String),
    Encrypted,
    Unsupported(String),
}

impl std::fmt::Display for PandapowerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPandapower => write!(
                f,
                "no pandapower network: the JSON is not what pandapower's to_json writes"
            ),
            Self::Json(what) => write!(f, "the JSON cannot be read: {what}"),
            Self::Old(version) => write!(
                f,
                "the network is of pandapower's format version {version}, which calls and measures \
                 things differently: load it in pandapower 3 or later (from_json) and save it \
                 (to_json) to convert it"
            ),
            Self::Encrypted => write!(
                f,
                "the network is encrypted: save it in pandapower without an encryption key"
            ),
            Self::Unsupported(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for PandapowerError {}

/// A table of the network.
#[derive(Debug, Default)]
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
    /// Each row's index, as text.
    pub index: Vec<String>,
    rows: Vec<Vec<Json>>,
    column: HashMap<String, usize>,
    row: HashMap<String, usize>,
}

/// A row of a table.
#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    pub table: &'a Table,
    pub at: usize,
}

/// A network as its tables.
#[derive(Debug, Default)]
pub struct Network {
    pub format_version: String,
    pub frequency: f64,
    /// The base of the per unit values that say no other, MVA.
    pub base_mva: f64,
    /// Whether the results are those of a load flow that found a solution.
    pub converged: bool,
    pub tables: Vec<Table>,
    /// What else there is, by name, that pandapower does not write by itself.
    pub others: Vec<String>,
    empty: Table,
}

/// An index or a reference to one: `5` for the number 5 or 5.0.
fn index_text(v: &Json) -> Option<String> {
    match v {
        Json::Number(n) => match n.as_i64() {
            Some(n) => Some(n.to_string()),
            None => n.as_f64().map(|v| v.to_string()),
        },
        Json::String(text) => Some(text.clone()),
        _ => None,
    }
}

impl Table {
    fn of(name: &str, frame: &Map<String, Json>) -> Result<Self, PandapowerError> {
        let bad = |what: &str| PandapowerError::Json(format!("table {name}: {what}"));
        let inner;
        let content = match frame.get("_object") {
            Some(Json::String(text)) => {
                inner = serde_json::from_str(text).map_err(|e| bad(&e.to_string()))?;
                &inner
            }
            Some(object) => object,
            None => return Err(bad("without content")),
        };
        let list = |key: &str| content.get(key).and_then(Json::as_array);
        let (Some(columns), Some(index), Some(data)) =
            (list("columns"), list("index"), list("data"))
        else {
            return Err(bad(
                "not as columns, index and data, which is how to_json writes a table",
            ));
        };
        let text = |v: &Json| index_text(v).unwrap_or_else(|| v.to_string());
        let columns: Vec<String> = columns.iter().map(text).collect();
        let index: Vec<String> = index.iter().map(text).collect();
        let rows: Option<Vec<Vec<Json>>> = data.iter().map(|r| r.as_array().cloned()).collect();
        let rows = rows
            .filter(|rows| {
                rows.len() == index.len() && rows.iter().all(|r| r.len() == columns.len())
            })
            .ok_or_else(|| bad("its rows do not fit its index and columns"))?;
        let places = |of: &[String]| {
            let of = of.iter().enumerate();
            of.map(|(i, name)| (name.clone(), i)).collect()
        };
        Ok(Self {
            name: name.to_string(),
            column: places(&columns),
            row: places(&index),
            columns,
            index,
            rows,
        })
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn rows(&self) -> impl Iterator<Item = Row<'_>> {
        (0..self.len()).map(|at| Row { table: self, at })
    }

    /// The row of `index`.
    pub fn row(&self, index: &str) -> Option<Row<'_>> {
        self.row.get(index).map(|&at| Row { table: self, at })
    }
}

impl<'a> Row<'a> {
    pub fn index(self) -> &'a str {
        &self.table.index[self.at]
    }

    /// What `column` has, which is nothing where it is null.
    pub fn get(self, column: &str) -> Option<&'a Json> {
        let k = *self.table.column.get(column)?;
        Some(&self.table.rows[self.at][k]).filter(|v| !v.is_null())
    }

    pub fn num(self, column: &str) -> Option<f64> {
        match self.get(column)? {
            Json::Number(n) => n.as_f64(),
            Json::String(text) => text.trim().parse().ok(),
            _ => None,
        }
        .filter(|v: &f64| v.is_finite())
    }

    pub fn or(self, column: &str, or: f64) -> f64 {
        self.num(column).unwrap_or(or)
    }

    /// A number above zero.
    pub fn positive(self, column: &str) -> Option<f64> {
        self.num(column).filter(|v| *v > 0.0)
    }

    pub fn text(self, column: &str) -> Option<&'a str> {
        let text = self.get(column)?.as_str()?.trim();
        // What pandas makes of a missing text when it turns it into one.
        (!matches!(text, "" | "None" | "nan")).then_some(text)
    }

    /// Whether `column` is true; not where it is missing.
    pub fn is(self, column: &str) -> bool {
        self.flag(column) == Some(true)
    }

    pub fn flag(self, column: &str) -> Option<bool> {
        match self.get(column)? {
            Json::Bool(v) => Some(*v),
            Json::Number(n) => n.as_f64().map(|v| v != 0.0),
            _ => None,
        }
    }

    /// The index of the row of another table that `column` names.
    pub fn refer(self, column: &str) -> Option<String> {
        index_text(self.get(column)?)
    }

    /// The row's name, or what it is where it has none.
    pub fn name(self) -> String {
        let given = self.get("name").and_then(index_text);
        let given = given.map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "));
        match given.filter(|n| !matches!(n.as_str(), "" | "None" | "nan")) {
            Some(name) => name,
            None => {
                let kind = self.table.name.replace('_', " ");
                let (first, rest) = kind.split_at(1);
                format!("{}{rest} {}", first.to_uppercase(), self.index())
            }
        }
    }

    /// The columns of the row that have a value and that `keep` takes.
    pub fn fields(self, keep: impl Fn(&str, &Json) -> bool) -> Fields {
        let of = self.table.columns.iter().zip(&self.table.rows[self.at]);
        of.filter(|(name, v)| !v.is_null() && keep(name, v))
            .map(|(name, v)| (name.clone(), value_of(v)))
            .collect()
    }
}

fn value_of(v: &Json) -> Value {
    match v {
        Json::Number(n) => Value::Number(n.as_f64().unwrap_or_default()),
        Json::String(text) => Value::Text(text.clone()),
        Json::Array(all) => {
            let numbers: Option<Vec<f64>> = all.iter().map(Json::as_f64).collect();
            numbers.map_or_else(|| Value::Text(v.to_string()), Value::Numbers)
        }
        _ => Value::Text(v.to_string()),
    }
}

impl Network {
    /// The table `name`, an empty one where the file has none.
    pub fn table(&self, name: &str) -> &Table {
        let mut all = self.tables.iter();
        all.find(|t| t.name == name).unwrap_or(&self.empty)
    }
}

/// Whether `bytes` are those of a pandapower network: JSON that says so at its
/// beginning, before the first table.
pub fn is_pandapower(bytes: &[u8]) -> bool {
    let start = &bytes[..bytes.len().min(4096)];
    String::from_utf8_lossy(start).contains("\"pandapowerNet\"") || is_encrypted(bytes)
}

/// `to_json` with a key writes what the `cryptography` package calls a Fernet
/// token, of version 0x80, as a text.
fn is_encrypted(bytes: &[u8]) -> bool {
    let start = bytes.trim_ascii_start();
    let start = start.strip_prefix(b"\"").unwrap_or(start);
    start.starts_with(b"gAAAAA")
}

/// What `to_json` writes besides the tables of elements.
const KNOWN: &[&str] = &[
    "OPF_converged",
    "component_kv",
    "converged",
    "f_hz",
    "format_version",
    "name",
    "sn_mva",
    "std_types",
    "user_pf_options",
    "version",
];

pub fn parse(bytes: &[u8]) -> Result<Network, PandapowerError> {
    if is_encrypted(bytes) {
        return Err(PandapowerError::Encrypted);
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let json: Json =
        serde_json::from_slice(bytes).map_err(|e| PandapowerError::Json(e.to_string()))?;
    let is_network = json.get("_class").and_then(Json::as_str) == Some("pandapowerNet");
    let content = json.get("_object").and_then(Json::as_object);
    let content = content
        .filter(|_| is_network)
        .ok_or(PandapowerError::NotPandapower)?;

    let version = ["format_version", "version"]
        .into_iter()
        .find_map(|key| content.get(key).and_then(index_text))
        .unwrap_or_default();
    let major = version.split('.').next().and_then(|v| v.parse().ok());
    if major.is_none_or(|major: u32| major < FIRST) {
        return Err(PandapowerError::Old(match version.as_str() {
            "" => "unknown".to_string(),
            _ => version,
        }));
    }
    let number = |key: &str, or: f64| {
        let v = content.get(key).and_then(Json::as_f64);
        v.filter(|v| *v > 0.0).unwrap_or(or)
    };
    let mut network = Network {
        frequency: number("f_hz", 50.0),
        base_mva: number("sn_mva", 1.0),
        converged: content.get("converged") == Some(&Json::Bool(true)),
        format_version: version,
        ..Network::default()
    };
    for (name, v) in content {
        let class = v.get("_class").and_then(Json::as_str);
        match v.as_object() {
            Some(frame) if class == Some("DataFrame") => {
                network.tables.push(Table::of(name, frame)?);
            }
            _ => {
                let nothing = match v {
                    Json::Null => true,
                    Json::Array(all) => all.is_empty(),
                    Json::Object(all) => all.is_empty(),
                    _ => false,
                };
                if !nothing && !name.starts_with('_') && !KNOWN.contains(&name.as_str()) {
                    network.others.push(name.clone());
                }
            }
        }
    }
    Ok(network)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(version: &str, bus: &str) -> String {
        format!(
            r#"{{"_module": "pandapower.auxiliary", "_class": "pandapowerNet", "_object":
            {{"bus": {bus}, "format_version": "{version}", "f_hz": 60.0, "mine": [1]}}}}"#
        )
    }

    const SPLIT: &str =
        r#"{"columns":["name","vn_kv"],"index":[3,7],"data":[["a",20.0],[null,0.4]]}"#;

    #[test]
    fn a_table_is_read_as_text_and_as_an_object() {
        let text = Json::from(SPLIT).to_string();
        for content in [text.as_str(), SPLIT] {
            let bus = format!(r#"{{"_class": "DataFrame", "_object": {content}}}"#);
            let n = parse(network("3.1.0", &bus).as_bytes()).unwrap();
            assert_eq!((n.frequency, n.others.len()), (60.0, 1));
            let row = n.table("bus").row("7").unwrap();
            assert_eq!(row.num("vn_kv"), Some(0.4));
            assert_eq!(row.name(), "Bus 7");
            assert!(n.table("line").is_empty());
        }
    }

    #[test]
    fn other_files_are_told_of() {
        let old = parse(network("2.14.1", "null").as_bytes()).unwrap_err();
        assert!(old.to_string().contains("2.14.1"), "{old}");
        assert!(matches!(parse(b"{}"), Err(PandapowerError::NotPandapower)));
        assert!(matches!(
            parse(b"\"gAAAAABm\""),
            Err(PandapowerError::Encrypted)
        ));
        let bus = r#"{"_class": "DataFrame", "_object": "{\"columns\":[\"a\"],\"index\":[1],\"data\":[[]]}"}"#;
        let short = parse(network("3.0.0", bus).as_bytes()).unwrap_err();
        assert!(short.to_string().contains("table bus"), "{short}");
        assert!(is_pandapower(network("3.0.0", "null").as_bytes()));
        assert!(!is_pandapower(b"{\"format\": \"matpower\"}"));
    }
}
