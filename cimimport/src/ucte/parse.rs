//! Reading a UCTE-DEF file into its records, the values as the file gives
//! them.
//!
//! The record layout is gridoxide's (`src/ucte.rs`), which reads the same
//! blocks for its solver; this keeps the records instead of solving them, and
//! reads the columns a model needs besides: names, a node's status and plant
//! type, a transformer's rated power.
//!
//! - **Files are Latin-1, and columns are counted in bytes.** Decoding as UTF-8
//!   would let one accented character in a name shift every field after it,
//!   so records are sliced as bytes and each byte decodes to one character.
//! - **Short records are allowed.** UCTE writers leave out trailing fields
//!   rather than padding them: a field past a record's end is absent.
//! - **Blocks**: `##C` (comments), `##N` with its `##Z<country>` sub-headers,
//!   `##L`, `##T` and `##R`. Any other (`##TT`, `##E`) is skipped, and said.

use std::collections::HashSet;

use crate::source::{Fields, SourceRecord, Value};

#[derive(Debug)]
pub enum UcteError {
    /// A record refers to a node no `##N` record defines.
    UnknownNode { record: String, node: String },
    /// A node code whose voltage class (its 7th character) is not `0` to `9`.
    BadVoltageClass { node: String, class: char },
    /// A record too short to hold its mandatory fields.
    TruncatedRecord { block: char, line: usize },
    /// Two records of one kind with the same id.
    Duplicate { what: &'static str, id: String },
    /// A data line before any `##` block header.
    DataOutsideBlock { line: usize },
    /// No node at all.
    NoNodes,
    /// Writing the model failed.
    Write(String),
}

impl std::fmt::Display for UcteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UcteError::UnknownNode { record, node } => {
                write!(f, "record `{record}` refers to undefined node `{node}`")
            }
            UcteError::BadVoltageClass { node, class } => {
                write!(f, "node `{node}` has unknown voltage class `{class}`")
            }
            UcteError::TruncatedRecord { block, line } => {
                write!(f, "##{block} record on line {line} is too short")
            }
            UcteError::Duplicate { what, id } => write!(f, "{what} `{id}` is defined twice"),
            UcteError::DataOutsideBlock { line } => {
                write!(f, "line {line} carries data before any `##` block header")
            }
            UcteError::NoNodes => write!(f, "the file defines no nodes"),
            UcteError::Write(e) => write!(f, "writing the model: {e}"),
        }
    }
}

impl std::error::Error for UcteError {}

/// A `##N` record.
#[derive(Clone, Debug)]
pub struct Node {
    /// The 8-character node code, as the file writes it (a 7-character code
    /// ends in a blank).
    pub code: String,
    /// The geographical name, columns 10 to 21.
    pub name: String,
    /// The ISO code of the `##Z<cc>` sub-header it appears under.
    pub country: Option<String>,
    /// 0 real, 1 equivalent.
    pub status: i32,
    /// 0 P and Q constant, 1 Q and θ constant, 2 P and U constant, 3 U and θ
    /// constant (the slack).
    pub kind: i32,
    /// The voltage a type 2 or 3 node holds, kV.
    pub voltage: Option<f64>,
    /// Load, MW and MVAr, consuming positive.
    pub p_load: Option<f64>,
    pub q_load: Option<f64>,
    /// Generation, MW and MVAr, **producing negative**.
    pub p_gen: Option<f64>,
    pub q_gen: Option<f64>,
    /// Permissible generation, producing negative: `p_min` is the larger
    /// output's figure, as the fields are named for the negated values.
    pub p_min: Option<f64>,
    pub p_max: Option<f64>,
    pub q_min: Option<f64>,
    pub q_max: Option<f64>,
    /// Those given of columns 98 to 126: the static of the primary control (%),
    /// its nominal power (MW), the three-phase short-circuit power (MVA) and
    /// the X/R ratio.
    pub dynamic: Fields,
    /// The power plant type, column 128: H hydro, N nuclear, L lignite, C
    /// coal, G gas, O oil, W wind, F further.
    pub plant: Option<char>,
}

impl Node {
    /// The voltage class, the code's 7th character.
    pub fn class(&self) -> char {
        self.code.chars().nth(6).unwrap_or(' ')
    }

    /// Whether this is an X-node, a point on a border.
    pub fn is_x(&self) -> bool {
        self.code.starts_with('X')
    }
}

/// A `##L` or `##T` record.
#[derive(Clone, Debug)]
pub struct Branch {
    /// The 19-character element id: node 1, node 2 and the order code.
    pub id: String,
    pub node1: String,
    pub node2: String,
    /// 0, 1, 2 in operation (real, equivalent, busbar coupler); 8, 9, 7 the
    /// same out of operation.
    pub status: i32,
    /// Ω.
    pub r: f64,
    pub x: f64,
    /// µS.
    pub b: f64,
    /// The permanent current limit, A.
    pub i_max: Option<f64>,
    /// The element name, if any.
    pub name: String,
    /// A transformer's own fields.
    pub transformer: Option<TransformerFields>,
}

#[derive(Clone, Debug)]
pub struct TransformerFields {
    /// Rated voltages of node 1's winding (the non-regulated one, to which r, x,
    /// b and g refer) and of node 2's (the regulated one), kV.
    pub u1: f64,
    pub u2: f64,
    /// Rated power, MVA.
    pub s: Option<f64>,
    /// µS.
    pub g: f64,
}

impl Branch {
    /// Status 7, 8 and 9: out of operation.
    pub fn out(&self) -> bool {
        matches!(self.status, 7..=9)
    }

    /// Status 2 and 7: a busbar coupler, a switch rather than a branch.
    pub fn coupler(&self) -> bool {
        matches!(self.status, 2 | 7)
    }

    /// Status 1 and 9: an equivalent element.
    pub fn equivalent(&self) -> bool {
        matches!(self.status, 1 | 9)
    }
}

/// A `##R` record: a transformer's tap changers.
#[derive(Clone, Debug, Default)]
pub struct Regulation {
    pub ratio: Option<RatioRegulation>,
    pub angle: Option<AngleRegulation>,
}

/// Columns 21 to 38: the voltage (ratio) regulation.
#[derive(Clone, Copy, Debug)]
pub struct RatioRegulation {
    /// Voltage step, % of node 2's rated voltage.
    pub du: f64,
    /// Steps −n to n, at `position`.
    pub n: i32,
    pub position: i32,
    /// The voltage it holds, kV.
    pub target_kv: Option<f64>,
}

/// Columns 40 to 68: the angle (phase) regulation.
#[derive(Clone, Copy, Debug)]
pub struct AngleRegulation {
    /// Voltage step, % of node 2's rated voltage, at angle `theta` (degrees)
    /// to its voltage.
    pub du: f64,
    pub theta: f64,
    pub n: i32,
    pub position: i32,
    /// The active power it holds, MW.
    pub target_mw: Option<f64>,
    /// `SYMM`, or `ASYM` (false).
    pub symmetrical: bool,
}

/// A UCTE-DEF file's records.
#[derive(Clone, Debug, Default)]
pub struct UcteFile {
    /// `##C` lines, in file order.
    pub comments: Vec<String>,
    pub nodes: Vec<Node>,
    /// `##L` records, then `##T`, in file order.
    pub lines: Vec<Branch>,
    pub transformers: Vec<Branch>,
    /// `##R` records by transformer id, in file order.
    pub regulations: Vec<(String, Regulation)>,
    /// Blocks skipped, by name (`TT`, `E`), with their lines.
    pub skipped: Vec<(String, Vec<SourceRecord>)>,
}

/// Nominal voltage of a voltage class, kV. The order is the format's: `8` and
/// `9` were added when 330 and 500 kV networks joined.
pub fn class_kv(class: char) -> Option<f64> {
    Some(match class {
        '0' => 750.0,
        '1' => 380.0,
        '2' => 220.0,
        '3' => 150.0,
        '4' => 120.0,
        '5' => 110.0,
        '6' => 70.0,
        '7' => 27.0,
        '8' => 330.0,
        '9' => 500.0,
        _ => return None,
    })
}

/// One line, sliced by byte position.
struct Record<'a>(&'a [u8]);

impl<'a> Record<'a> {
    fn slice(&self, from: usize, to: usize) -> &'a [u8] {
        let (lo, hi) = (from.min(self.0.len()), to.min(self.0.len()));
        &self.0[lo..hi.max(lo)]
    }

    /// Latin-1: each byte one character.
    fn text(&self, from: usize, to: usize) -> String {
        self.slice(from, to).iter().map(|&b| b as char).collect()
    }

    fn trimmed(&self, from: usize, to: usize) -> String {
        self.text(from, to).trim().to_string()
    }

    fn number(&self, from: usize, to: usize) -> Option<f64> {
        self.trimmed(from, to).parse().ok()
    }

    fn integer(&self, from: usize, to: usize) -> Option<i32> {
        self.trimmed(from, to).parse().ok()
    }

    fn digit(&self, i: usize) -> Option<i32> {
        self.0
            .get(i)
            .and_then(|&b| (b as char).to_digit(10))
            .map(|d| d as i32)
    }

    fn is_blank(&self) -> bool {
        self.0.iter().all(|b| b.is_ascii_whitespace())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Block {
    /// Before the first header: data here is malformed.
    None,
    Comments,
    Nodes,
    Lines,
    Transformers,
    Regulations,
    Skip,
}

pub fn parse(bytes: &[u8]) -> Result<UcteFile, UcteError> {
    let mut file = UcteFile::default();
    let mut block = Block::None;
    let mut country: Option<String> = None;
    // The skipped block that lines go to.
    let mut into: Option<usize> = None;
    for (n, raw) in bytes.split(|&b| b == b'\n').enumerate() {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let record = Record(raw);
        let line = n + 1;
        if raw.starts_with(b"##") {
            let tag = record.text(2, raw.len());
            let tag = tag.trim_end();
            // Longest names first: `##TT` is not `##T`.
            block = if tag.starts_with("TT") {
                into = Some(skipped(&mut file.skipped, "TT"));
                Block::Skip
            } else if let Some(code) = tag.strip_prefix('Z') {
                // A country sub-header inside the node block: every node until
                // the next one is that country's.
                let code = code.trim();
                country = (!code.is_empty()).then(|| code.to_string());
                Block::Nodes
            } else if tag.starts_with('N') {
                Block::Nodes
            } else if tag.starts_with('L') {
                Block::Lines
            } else if tag.starts_with('T') {
                Block::Transformers
            } else if tag.starts_with('R') {
                Block::Regulations
            } else if let Some(comment) = tag.strip_prefix('C') {
                // `##C 2007.05.01`: the header line's own text is a comment too.
                let comment = comment.trim();
                if !comment.is_empty() {
                    file.comments.push(comment.to_string());
                }
                Block::Comments
            } else {
                let name = tag.split_whitespace().next().unwrap_or("").to_string();
                into = (!name.is_empty()).then(|| skipped(&mut file.skipped, &name));
                Block::Skip
            };
            continue;
        }
        if record.is_blank() {
            continue;
        }
        match block {
            Block::Comments => file.comments.push(record.trimmed(0, raw.len())),
            Block::Nodes => {
                let mut node = node(&record, line)?;
                node.country = country.clone();
                file.nodes.push(node);
            }
            Block::Lines => file.lines.push(branch(&record, line, false)?),
            Block::Transformers => file.transformers.push(branch(&record, line, true)?),
            Block::Regulations => file.regulations.push(regulation(&record, line)?),
            Block::Skip => {
                if let Some(k) = into {
                    let (name, lines) = &mut file.skipped[k];
                    let text = Value::Text(record.text(0, raw.len()).trim_end().to_string());
                    lines.push(SourceRecord::new(name, line, vec![("line".into(), text)]));
                }
            }
            Block::None => return Err(UcteError::DataOutsideBlock { line }),
        }
    }
    if file.nodes.is_empty() {
        return Err(UcteError::NoNodes);
    }
    check(&file)?;
    Ok(file)
}

/// The place of the block `name` in `list`.
fn skipped(list: &mut Vec<(String, Vec<SourceRecord>)>, name: &str) -> usize {
    list.iter().position(|(s, _)| s == name).unwrap_or_else(|| {
        list.push((name.to_string(), Vec::new()));
        list.len() - 1
    })
}

/// Codes and ids are unique, nodes are known, voltage classes are.
fn check(file: &UcteFile) -> Result<(), UcteError> {
    let mut codes = HashSet::new();
    for node in &file.nodes {
        if !codes.insert(node.code.as_str()) {
            return Err(UcteError::Duplicate {
                what: "node",
                id: node.code.clone(),
            });
        }
        if class_kv(node.class()).is_none() {
            return Err(UcteError::BadVoltageClass {
                node: node.code.clone(),
                class: node.class(),
            });
        }
    }
    // Ids are unique within a block: a line and a transformer may share one
    // (OpenRAO's `TestCase12NodesDoubledPstLine.uct`).
    let (mut lines, mut transformers) = (HashSet::new(), HashSet::new());
    for branch in file.lines.iter().chain(&file.transformers) {
        let (ids, what) = match branch.transformer {
            None => (&mut lines, "line"),
            Some(_) => (&mut transformers, "transformer"),
        };
        if !ids.insert(branch.id.as_str()) {
            return Err(UcteError::Duplicate {
                what,
                id: branch.id.clone(),
            });
        }
        for node in [&branch.node1, &branch.node2] {
            if !codes.contains(node.as_str()) {
                return Err(UcteError::UnknownNode {
                    record: branch.id.clone(),
                    node: node.clone(),
                });
            }
        }
    }
    let mut regulated = HashSet::new();
    for (id, _) in &file.regulations {
        if !regulated.insert(id.as_str()) {
            return Err(UcteError::Duplicate {
                what: "regulation",
                id: id.clone(),
            });
        }
    }
    Ok(())
}

fn node(r: &Record, line: usize) -> Result<Node, UcteError> {
    if r.0.len() < 25 {
        return Err(UcteError::TruncatedRecord { block: 'N', line });
    }
    Ok(Node {
        code: r.text(0, 8),
        name: r.trimmed(9, 21),
        country: None,
        status: r.digit(22).unwrap_or(0),
        kind: r.digit(24).unwrap_or(0),
        voltage: r.number(26, 32),
        p_load: r.number(33, 40),
        q_load: r.number(41, 48),
        p_gen: r.number(49, 56),
        q_gen: r.number(57, 64),
        p_min: r.number(65, 72),
        p_max: r.number(73, 80),
        q_min: r.number(81, 88),
        q_max: r.number(89, 96),
        dynamic: [
            ("primary control static", 97, 102),
            ("primary control power", 103, 110),
            ("short-circuit power", 111, 118),
            ("X/R", 119, 126),
        ]
        .into_iter()
        .filter_map(|(name, from, to)| {
            let text = r.trimmed(from, to);
            let value = match r.number(from, to) {
                Some(v) => Value::Number(v),
                None if text.is_empty() => return None,
                None => Value::Text(text),
            };
            Some((name.to_string(), value))
        })
        .collect(),
        plant: r
            .0
            .get(127)
            .map(|&b| b as char)
            .filter(|c| !c.is_whitespace()),
    })
}

fn branch(r: &Record, line: usize, transformer: bool) -> Result<Branch, UcteError> {
    if r.0.len() < 21 {
        let block = if transformer { 'T' } else { 'L' };
        return Err(UcteError::TruncatedRecord { block, line });
    }
    type Cols = (usize, usize);
    let common = |r_at: Cols, x_at: Cols, b_at: Cols, i_at: Cols, name_at: Cols| Branch {
        id: r.text(0, 19),
        node1: r.text(0, 8),
        node2: r.text(9, 17),
        status: r.digit(20).unwrap_or(0),
        r: r.number(r_at.0, r_at.1).unwrap_or(0.0),
        x: r.number(x_at.0, x_at.1).unwrap_or(0.0),
        b: r.number(b_at.0, b_at.1).unwrap_or(0.0),
        i_max: r.number(i_at.0, i_at.1),
        name: r.trimmed(name_at.0, name_at.1),
        transformer: None,
    };
    if !transformer {
        return Ok(common((22, 28), (29, 35), (36, 44), (45, 51), (52, 64)));
    }
    let mut t = common((40, 46), (47, 53), (54, 62), (70, 76), (77, 89));
    t.transformer = Some(TransformerFields {
        u1: r.number(22, 27).unwrap_or(0.0),
        u2: r.number(28, 33).unwrap_or(0.0),
        s: r.number(34, 39),
        g: r.number(63, 69).unwrap_or(0.0),
    });
    Ok(t)
}

fn regulation(r: &Record, line: usize) -> Result<(String, Regulation), UcteError> {
    if r.0.len() < 19 {
        return Err(UcteError::TruncatedRecord { block: 'R', line });
    }
    let mut reg = Regulation::default();
    let (du, n, np, kv) = (
        r.number(20, 25),
        r.integer(26, 28),
        r.integer(29, 32),
        r.number(33, 38),
    );
    if du.is_some() || n.is_some() || np.is_some() || kv.is_some() {
        reg.ratio = Some(RatioRegulation {
            du: du.unwrap_or(0.0),
            n: n.unwrap_or(0),
            position: np.unwrap_or(0),
            target_kv: kv,
        });
    }
    let (du, theta, n, np, mw, kind) = (
        r.number(39, 44),
        r.number(45, 50),
        r.integer(51, 53),
        r.integer(54, 57),
        r.number(58, 63),
        r.trimmed(64, 68),
    );
    if du.is_some() || theta.is_some() || n.is_some() || np.is_some() || mw.is_some() {
        reg.angle = Some(AngleRegulation {
            du: du.unwrap_or(0.0),
            theta: theta.unwrap_or(0.0),
            n: n.unwrap_or(0),
            position: np.unwrap_or(0),
            target_mw: mw,
            symmetrical: !kind.eq_ignore_ascii_case("ASYM"),
        });
    }
    Ok((r.text(0, 19), reg))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\
##C 2007.05.01
A comment
##N
##ZBE
BBE1AA11 BE1          0 2 400.00 2000.00 0.00000 -1500.0 0.00000 9000.00 -9000.0 9000.00 -9000.0                               N
BBE2AA11 BE2          0 0 400.00 1000.00 100.000 0.00000 0.00000
##ZXX
XBEFR111              1 0        0.00000 0.00000 0.00000 0.00000
##L
BBE1AA11 BBE2AA11 1 0 0.5000 10.000 12.00000   5000 BR BE1BE2
BBE2AA11 XBEFR111 1 8 0.0000 10.000 0.000000   5000
BBE1AA11 BBE2AA11 2 2 0.0000 0.0000 0.000000
##T
BBE1AA11 BBE2AA11 3 0 400.0 220.0 1000. 0.2000 15.000 -5.49000 2.4000   2000 TR
##R
BBE1AA11 BBE2AA11 3 1.250  5   1       0.625 90.00 16  -3       SYMM
##TT
anything
";

    #[test]
    fn reads_every_record() {
        let f = parse(FILE.as_bytes()).unwrap();
        assert_eq!(f.comments, ["2007.05.01", "A comment"]);
        assert_eq!(f.nodes.len(), 3);
        let n = &f.nodes[0];
        assert_eq!(n.code, "BBE1AA11");
        assert_eq!(n.name, "BE1");
        assert_eq!(n.country.as_deref(), Some("BE"));
        assert_eq!((n.status, n.kind, n.class()), (0, 2, '1'));
        assert_eq!(n.voltage, Some(400.0));
        assert_eq!((n.p_load, n.p_gen), (Some(2000.0), Some(-1500.0)));
        assert_eq!((n.p_min, n.p_max), (Some(9000.0), Some(-9000.0)));
        assert_eq!(n.plant, Some('N'));
        assert_eq!(f.nodes[1].q_load, Some(100.0));
        assert_eq!(f.nodes[1].p_min, None, "a short record leaves fields out");
        assert!(f.nodes[2].is_x());
        assert_eq!(f.nodes[2].country.as_deref(), Some("XX"));

        assert_eq!(f.lines.len(), 3);
        let l = &f.lines[0];
        assert_eq!(l.id, "BBE1AA11 BBE2AA11 1");
        assert_eq!((l.r, l.x, l.b, l.i_max), (0.5, 10.0, 12.0, Some(5000.0)));
        assert_eq!(l.name, "BR BE1BE2");
        assert!(f.lines[1].out() && !f.lines[1].coupler());
        assert!(f.lines[2].coupler() && !f.lines[2].out());

        let t = &f.transformers[0];
        let tf = t.transformer.as_ref().unwrap();
        assert_eq!(
            (tf.u1, tf.u2, tf.s, tf.g),
            (400.0, 220.0, Some(1000.0), 2.4)
        );
        assert_eq!((t.r, t.x, t.b, t.i_max), (0.2, 15.0, -5.49, Some(2000.0)));
        assert_eq!(t.name, "TR");

        let (id, reg) = &f.regulations[0];
        assert_eq!(id, "BBE1AA11 BBE2AA11 3");
        let ratio = reg.ratio.unwrap();
        assert_eq!((ratio.du, ratio.n, ratio.position), (1.25, 5, 1));
        let angle = reg.angle.unwrap();
        assert_eq!(
            (angle.du, angle.theta, angle.n, angle.position),
            (0.625, 90.0, 16, -3)
        );
        assert!(angle.symmetrical);
        assert_eq!(f.skipped.len(), 1);
        assert_eq!(f.skipped[0].0, "TT");
        assert!(!f.skipped[0].1.is_empty());
    }

    #[test]
    fn columns_are_bytes() {
        // `é` is one byte in Latin-1: the fields after it stay in place.
        let mut bytes =
            b"##N\n##ZFR\nFFR1AA11 Mont\xe9limar   0 2 400.00 10.0000 0.00000 -10.000\n".to_vec();
        bytes.extend_from_slice(b"FFR2AA11 B            0 0 400.00 0.00000 0.00000 0.00000\n");
        let f = parse(&bytes).unwrap();
        assert_eq!(f.nodes[0].name, "Mont\u{e9}limar");
        assert_eq!(f.nodes[0].p_gen, Some(-10.0));
    }

    #[test]
    fn what_cannot_be_read_is_an_error() {
        let bad = |text: &str| parse(text.as_bytes()).unwrap_err().to_string();
        assert!(bad("BBE1AA11 x\n").contains("before any `##`"));
        assert!(bad("##N\n").contains("no nodes"));
        assert!(bad("##N\nBBE1AA11 B\n").contains("too short"));
        assert!(bad("##N\nBBE1AAX1 B            0 0\n").contains("voltage class"));
        assert!(
            bad("##N\nBBE1AA11 B            0 0\nBBE1AA11 B            0 0\n")
                .contains("defined twice")
        );
        assert!(
            bad("##N\nBBE1AA11 B            0 0\n##L\nBBE1AA11 BBE9AA11 1 0 0.0 1.0 0.0\n")
                .contains("undefined node `BBE9AA11`")
        );
    }
}
