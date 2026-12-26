//! Reading PowerFactory's DGS files.
//!
//! A DGS file is a list of tables, one per class. `$$ElmLne;ID(a:40);…`
//! names a class and its columns with their types, and each line below it is
//! an object, its values between semicolons. An object is told by its first
//! column (`ID` up to version 6, `FID` from 7), and a column of type `p` holds
//! another object's. Vectors and matrices are columns of their own, `rX:0`,
//! `mTaps:2:1`, or name rows of a `Matrix` table.
//!
//! Which columns a table has is up to whoever exported the file, so nothing
//! here asks for any: a column that is missing and one left empty read alike.

use std::collections::HashMap;
use std::rc::Rc;

use crate::source::{Fields, Value};

/// Why a DGS file could not be converted.
#[derive(Debug)]
pub enum DgsError {
    /// No `$$` line: some other file.
    NotDgs,
    Unsupported(String),
}

impl std::fmt::Display for DgsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotDgs => write!(f, "no DGS file: it has no table ($$Class;…)"),
            Self::Unsupported(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for DgsError {}

#[derive(Debug)]
struct Table {
    class: String,
    columns: HashMap<String, usize>,
    /// Their names in the file's order, with whether they hold numbers.
    named: Vec<(String, bool)>,
    width: usize,
}

/// A row of a table.
#[derive(Debug)]
pub struct Object {
    table: Rc<Table>,
    /// Its row number or key, by which others refer to it.
    pub id: String,
    values: Vec<String>,
}

impl Object {
    pub fn class(&self) -> &str {
        &self.table.class
    }

    /// All values given, by their columns. A number that is not set is none.
    pub fn row(&self) -> Fields {
        let columns = self.table.named.iter().zip(&self.values);
        columns
            .filter_map(|((name, numeric), text)| {
                let text = text.trim();
                let value = match number(text).filter(|_| *numeric) {
                    Some(v) if v <= f64::from(i32::MIN) => return None,
                    Some(v) => Value::Number(v),
                    None if text.is_empty() => return None,
                    None => Value::Text(text.to_string()),
                };
                Some((name.clone(), value))
            })
            .collect()
    }

    /// The value of `column`, where there is one.
    pub fn text(&self, column: &str) -> Option<&str> {
        let value = self.values.get(*self.table.columns.get(column)?)?.trim();
        (!value.is_empty()).then_some(value)
    }

    pub fn num(&self, column: &str) -> Option<f64> {
        self.text(column).and_then(number)
    }

    /// A number above zero: many a quantity is 0 where it is not given.
    pub fn positive(&self, column: &str) -> Option<f64> {
        self.num(column).filter(|v| *v > 0.0)
    }

    pub fn or(&self, column: &str, default: f64) -> f64 {
        self.num(column).unwrap_or(default)
    }

    pub fn int(&self, column: &str) -> Option<i64> {
        let v = self.num(column)?;
        // PowerFactory's own "not set".
        (v > f64::from(i32::MIN)).then_some(v as i64)
    }

    pub fn is(&self, column: &str) -> bool {
        self.int(column) == Some(1)
    }

    pub fn name(&self) -> &str {
        self.text("loc_name").unwrap_or_default()
    }

    /// The texts of the vector `name`, empty ones included.
    pub fn texts(&self, name: &str) -> Vec<&str> {
        let size = self.int(&format!("{name}:SIZEROW")).unwrap_or(0).max(0);
        (0..size)
            .map_while(|k| {
                let column = format!("{name}:{k}");
                self.table.columns.contains_key(&column).then_some(column)
            })
            .map(|column| self.text(&column).unwrap_or_default())
            .collect()
    }

    /// The numbers of the vector `name`, up to the first that is none.
    pub fn vector(&self, name: &str) -> Vec<f64> {
        self.texts(name).into_iter().map_while(number).collect()
    }
}

/// A number, with a decimal point or, as a German PowerFactory writes it, a
/// comma.
fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    let v: f64 = if text.contains(',') {
        text.replace(',', ".").parse().ok()?
    } else {
        text.parse().ok()?
    };
    v.is_finite().then_some(v)
}

/// A DGS file.
#[derive(Debug)]
pub struct File {
    pub version: Option<String>,
    pub objects: Vec<Object>,
    /// Rows that are to delete an object, in a file that updates a model.
    pub deleted: usize,
    /// Rows with more values than their table has columns.
    pub long: usize,
    /// The matrices of the `Matrix` table, by name: row, column and value.
    matrices: HashMap<String, Vec<(usize, usize, f64)>>,
}

/// The most rows or columns taken for a matrix's.
const LARGEST: usize = 100_000;

impl File {
    /// The row of `object`, with the matrices it names in the `Matrix` table as
    /// columns, as those of a table that has them itself.
    pub fn row(&self, object: &Object) -> Fields {
        let mut fields = object.row();
        let named: Vec<String> = (fields.iter())
            .filter_map(|(name, _)| Some(name.strip_suffix(":MATRIX")?.to_string()))
            .collect();
        for name in named {
            for (i, row) in self.matrix(object, &name).into_iter().enumerate() {
                fields.push((format!("{name}:{i}"), Value::Numbers(row)));
            }
        }
        fields
    }

    /// The matrix `name` of `object`, whether in columns of its own or in the
    /// `Matrix` table. What is missing in it is 0.
    pub fn matrix(&self, object: &Object, name: &str) -> Vec<Vec<f64>> {
        if let Some(named) = object.text(&format!("{name}:MATRIX")) {
            let Some(cells) = self.matrices.get(named) else {
                return Vec::new();
            };
            let size = |of: fn(&(usize, usize, f64)) -> usize| {
                cells.iter().map(of).max().map_or(0, |last| last + 1)
            };
            let mut rows = vec![vec![0.0; size(|c| c.1)]; size(|c| c.0)];
            for &(i, j, v) in cells {
                rows[i][j] = v;
            }
            return rows;
        }
        let size = |what: &str| {
            let n = object.int(&format!("{name}:{what}")).unwrap_or(0);
            usize::try_from(n).unwrap_or(0)
        };
        let columns = size("SIZECOL");
        (0..size("SIZEROW"))
            // A file may say it has more rows than it has columns for.
            .take_while(|i| {
                let first = format!("{name}:{i}:0");
                object.table.columns.contains_key(&first)
            })
            .map(|i| {
                (0..columns)
                    .map_while(|j| {
                        let column = format!("{name}:{i}:{j}");
                        let there = object.table.columns.contains_key(&column);
                        there.then(|| object.num(&column).unwrap_or(0.0))
                    })
                    .collect()
            })
            .collect()
    }
}

/// The values of a line: those with a semicolon in them are in quotes, and a
/// quote in those is doubled.
fn split(line: &str) -> Vec<String> {
    if !line.contains('"') {
        return line.split(';').map(str::to_string).collect();
    }
    let mut out = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                value.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if value.trim().is_empty() => quoted = true,
            ';' if !quoted => out.push(std::mem::take(&mut value)),
            _ => value.push(c),
        }
    }
    out.push(value);
    out
}

pub fn parse(bytes: &[u8]) -> Result<File, DgsError> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        // Latin-1, whose bytes are the first characters of Unicode.
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    };
    let mut file = File {
        version: None,
        objects: Vec::new(),
        deleted: 0,
        long: 0,
        matrices: HashMap::new(),
    };
    let mut table: Option<Rc<Table>> = None;
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("$$") {
            let mut parts = head.split(';');
            let class = parts.next().unwrap_or_default().trim().to_string();
            // `loc_name(a:40)`; a column given twice counts once.
            let mut columns = HashMap::new();
            let mut named = Vec::new();
            let mut width = 0;
            for (k, column) in parts.enumerate() {
                let (name, kind) = column.rsplit_once('(').unwrap_or((column, "a"));
                let numeric = kind.trim_start().starts_with(['r', 'i', 'd']);
                named.push((name.trim().to_string(), numeric));
                columns.entry(name.trim().to_string()).or_insert(k);
                width = k + 1;
            }
            table = Some(Rc::new(Table {
                class,
                columns,
                named,
                width,
            }));
            continue;
        }
        // Comments, and what is before the first table.
        let Some(table) = table.as_ref().filter(|_| !line.starts_with('*')) else {
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        let values = split(line);
        let filled = values.iter().rposition(|v| !v.trim().is_empty());
        if filled.is_some_and(|k| k >= table.width) {
            file.long += 1;
        }
        let id = values.first().map(|v| v.trim().to_string());
        let object = Object {
            table: table.clone(),
            id: id.unwrap_or_default(),
            values,
        };
        match object.class() {
            "General" => {
                if object.text("Descr") == Some("Version") {
                    file.version = object.text("Val").map(str::to_string);
                }
            }
            "Matrix" => {
                let at = |column| object.int(column).and_then(|v| usize::try_from(v).ok());
                if let (Some(i), Some(j), Some(v)) =
                    (at("MatRow"), at("MatColumn"), object.num("Val"))
                    && i.max(j) < LARGEST
                {
                    let cells = file.matrices.entry(object.id.clone()).or_default();
                    cells.push((i, j, v));
                }
            }
            _ if object.text("OP") == Some("D") => file.deleted += 1,
            _ => file.objects.push(object),
        }
    }
    if table.is_none() {
        return Err(DgsError::NotDgs);
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "* a comment
$$General;ID(a:40);Descr(a:40);Val(a:40)
1;Version;5.0

$$ElmTr2;ID(a:40);loc_name(a:40);fold_id(p);nntap(i);usetp(r);mTaps:SIZEROW(i);mTaps:SIZECOL(i);mTaps:0:0(r);mTaps:0:1(r);mTaps:1:0(r);mTaps:1:1(r)
  7;\"T;1 \"\"A\"\"\";3;-2147483648;1,025;2;2;400;-10;;5
$$ElmLne;ID(a:40);loc_name(a:40);GPScoords:MATRIX(a)
8;Größe;M_1
$$Matrix;FID(a:40);MatRow(i);MatColumn(i);Val(r)
M_1;0;0;49.5
M_1;1;1;8.5
";

    #[test]
    fn tables_read() {
        let file = parse(TEXT.as_bytes()).unwrap();
        assert_eq!(file.version.as_deref(), Some("5.0"));
        let [transformer, line] = &file.objects[..] else {
            panic!("{} objects", file.objects.len());
        };
        assert_eq!((transformer.class(), &*transformer.id), ("ElmTr2", "7"));
        assert_eq!(transformer.name(), "T;1 \"A\"");
        assert_eq!(transformer.num("usetp"), Some(1.025));
        assert_eq!(transformer.int("nntap"), None);
        assert_eq!(transformer.num("ntnum"), None);
        assert_eq!(
            file.matrix(transformer, "mTaps"),
            [[400.0, -10.0], [0.0, 5.0]]
        );
        assert_eq!(line.name(), "Größe");
        assert_eq!(file.matrix(line, "GPScoords"), [[49.5, 0.0], [0.0, 8.5]]);
    }

    #[test]
    fn latin_1_reads() {
        let bytes: Vec<u8> = "$$ElmNet;ID(a:40);loc_name(a:40)\n1;Süd\n"
            .chars()
            .map(|c| c as u8)
            .collect();
        assert_eq!(parse(&bytes).unwrap().objects[0].name(), "Süd");
    }

    #[test]
    fn other_files_are_refused() {
        assert!(matches!(parse(b"mpc.bus = [];"), Err(DgsError::NotDgs)));
        assert_eq!(parse(b"$$ElmNet;ID(a:40)\n1;x;y\n").unwrap().long, 1);
    }
}
