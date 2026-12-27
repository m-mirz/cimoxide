//! Reading IIDM's XML, and what both forms of a file share.
//!
//! Every version from 1.0 on is read by the names of its elements, which the
//! versions only ever changed in a few places. [`parse`] brings those to the
//! newer form, so that nothing after it has to know the version:
//!
//! - `danglingLine` is a `boundaryLine`, its `ucteXnodeCode` a `pairingKey`, and
//!   `shunt` a `shuntCompensator`;
//! - a shunt with its sections as attributes has a `shuntLinearModel`;
//! - a `tieLine` with the values of both halves refers to two boundary lines.
//!
//! What differs in attributes only, such as how a set point is called, is
//! where it is read.

use quick_xml::encoding::Decoder;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;

use crate::source::{Fields, Value};

/// Namespaces of IIDM itself: one of them, a version, and for a file that may
/// lack set points `equipment/` before that.
const NAMESPACES: [&str; 2] = [
    "http://www.powsybl.org/schema/iidm/",
    "http://www.itesla_project.eu/schema/iidm/",
];

/// How deep elements may be in one another. A file needs about ten.
const DEEPEST: usize = 100;

/// Why an IIDM file could not be converted.
#[derive(Debug)]
pub enum IidmError {
    /// Some other XML or JSON, or neither.
    NotIidm,
    /// XML that is not well-formed.
    Xml(String),
    /// JSON that cannot be read.
    Json(String),
    Unsupported(String),
}

impl std::fmt::Display for IidmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotIidm => write!(f, "no IIDM file: it does not begin with an IIDM network"),
            Self::Xml(what) => write!(f, "the XML is not well-formed: {what}"),
            Self::Json(what) => write!(f, "the JSON cannot be read: {what}"),
            Self::Unsupported(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for IidmError {}

/// An element, called by its name without a prefix.
#[derive(Clone, Debug, Default)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    pub fn get(&self, name: &str) -> Option<&str> {
        let mut all = self.attributes.iter();
        all.find(|(key, _)| key == name).map(|(_, v)| v.as_str())
    }

    /// The first of `names` that the element has: what the versions call
    /// differently.
    pub fn first(&self, names: &[&str]) -> Option<&str> {
        names.iter().find_map(|name| self.get(name))
    }

    /// A number. A file has `NaN` for one that is not set, and so has none.
    pub fn num(&self, name: &str) -> Option<f64> {
        number(self.get(name)?)
    }

    pub fn first_num(&self, names: &[&str]) -> Option<f64> {
        names.iter().find_map(|name| self.num(name))
    }

    pub fn or(&self, name: &str, or: f64) -> f64 {
        self.num(name).unwrap_or(or)
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        self.get(name)?.trim().parse().ok()
    }

    pub fn is(&self, name: &str) -> bool {
        self.get(name).is_some_and(|v| v.trim() == "true")
    }

    pub fn id(&self) -> &str {
        self.get("id").unwrap_or_default()
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// All the element says, that of its children by the path to them.
    pub fn row(&self) -> Fields {
        let mut fields = Fields::new();
        self.fields("", &mut fields);
        fields
    }

    fn fields(&self, path: &str, into: &mut Fields) {
        for (name, value) in &self.attributes {
            into.push((format!("{path}{name}"), value_of(value)));
        }
        if !self.text.is_empty() {
            let name = path.strip_suffix('.').unwrap_or("text");
            into.push((name.to_string(), value_of(&self.text)));
        }
        for (k, child) in self.children.iter().enumerate() {
            let same = |c: &&Element| c.name == child.name;
            let path = match self.children.iter().filter(same).count() {
                1 => format!("{path}{}.", child.name),
                _ => {
                    let nth = self.children[..k].iter().filter(same).count() + 1;
                    format!("{path}{}[{nth}].", child.name)
                }
            };
            child.fields(&path, into);
        }
    }

    fn set(&mut self, name: &str, value: impl ToString) {
        self.attributes.push((name.to_string(), value.to_string()));
    }

    fn rename(&mut self, from: &str, to: &str) {
        for (name, _) in &mut self.attributes {
            if name == from {
                *name = to.to_string();
            }
        }
    }

    pub(super) fn take(&mut self, name: &str) -> Option<String> {
        let at = self.attributes.iter().position(|(key, _)| key == name)?;
        Some(self.attributes.remove(at).1)
    }
}

/// A finite number.
pub fn number(text: &str) -> Option<f64> {
    text.trim().parse().ok().filter(|v: &f64| v.is_finite())
}

/// A value for the source data: a number where it is written as one and says no
/// more than that. Neither form of a file tells an identifier from a number, and
/// `0012`, or one of more digits than an `f64` has, would not be the same after.
pub fn value_of(text: &str) -> Value {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let digit = |k: usize| digits.as_bytes().get(k).is_some_and(u8::is_ascii_digit);
    let numeric = digit(0) || digits.starts_with('.');
    let filled = digits.starts_with('0') && digit(1);
    let long = digits.len() > 15 && digits.bytes().all(|c| c.is_ascii_digit());
    match number(text).filter(|_| numeric && !filled && !long) {
        Some(v) => Value::Number(v),
        None => Value::Text(text.to_string()),
    }
}

#[derive(Debug)]
pub struct File {
    /// The version's second number.
    pub minor: u32,
    /// The `network` element.
    pub network: Element,
}

/// The version that `uri` names, if it is IIDM's own.
fn version(uri: &[u8]) -> Option<&str> {
    let uri = std::str::from_utf8(uri).ok()?;
    let rest = NAMESPACES.iter().find_map(|n| uri.strip_prefix(n))?;
    let rest = rest.strip_prefix("equipment/").unwrap_or(rest);
    rest.starts_with(|c: char| c.is_ascii_digit())
        .then_some(rest)
}

pub fn parse(bytes: &[u8]) -> Result<File, IidmError> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = String::from_utf8_lossy(bytes);
    if super::json::is_json(&text) {
        return super::json::parse(&text);
    }
    let mut reader = NsReader::from_str(&text);
    let xml = |e: &dyn std::fmt::Display| IidmError::Xml(e.to_string());
    let mut minor = None;
    let mut open: Vec<Element> = Vec::new();
    loop {
        let (space, event) = reader.read_resolved_event().map_err(|e| match minor {
            Some(_) => xml(&e),
            None => IidmError::NotIidm,
        })?;
        let (start, empty) = match event {
            Event::Start(start) => (start, false),
            Event::Empty(start) => (start, true),
            Event::End(_) => {
                let Some(done) = open.pop() else {
                    return Err(IidmError::NotIidm);
                };
                if let Some(minor) = close(done, &mut open, minor)? {
                    return Ok(minor);
                }
                continue;
            }
            Event::Text(text) => {
                if let Some(element) = open.last_mut() {
                    element.text += text.unescape().map_err(|e| xml(&e))?.trim();
                }
                continue;
            }
            Event::CData(data) => {
                if let Some(element) = open.last_mut() {
                    element.text += &String::from_utf8_lossy(&data);
                }
                continue;
            }
            Event::Eof if minor.is_none() => return Err(IidmError::NotIidm),
            Event::Eof => return Err(IidmError::Xml("it ends within an element".into())),
            _ => continue,
        };
        if minor.is_none() {
            let of = match &space {
                ResolveResult::Bound(uri) => version(uri.0),
                _ => None,
            };
            let of = of.filter(|_| start.local_name().as_ref() == b"network");
            let of = of.ok_or(IidmError::NotIidm)?;
            minor = Some(second(&of.replace('_', "."))?);
        }
        if open.len() >= DEEPEST {
            return Err(IidmError::Unsupported("elements nested too deep".into()));
        }
        let element = element(&start, reader.decoder()).map_err(|e| xml(&e))?;
        if !empty {
            open.push(element);
        } else if let Some(file) = close(element, &mut open, minor)? {
            return Ok(file);
        }
    }
}

/// The second number of a version `1.x`.
fn second(version: &str) -> Result<u32, IidmError> {
    let Some(("1", second)) = version.split_once('.') else {
        return Err(IidmError::Unsupported(format!(
            "IIDM version {version} is not read, only 1.x"
        )));
    };
    second.parse().map_err(|_| IidmError::NotIidm)
}

fn finish(minor: u32, mut network: Element) -> File {
    halves(&mut network);
    File { minor, network }
}

/// The file of a `network` that is read whole.
pub(super) fn whole(version: &str, network: Element) -> Result<File, IidmError> {
    Ok(finish(second(version)?, network))
}

/// `done` into the element it is in, or as the file if it is in none.
fn close(
    done: Element,
    open: &mut [Element],
    minor: Option<u32>,
) -> Result<Option<File>, IidmError> {
    let done = renew(done);
    let Some(parent) = open.last_mut() else {
        let minor = minor.ok_or(IidmError::NotIidm)?;
        return Ok(Some(finish(minor, done)));
    };
    parent.children.push(done);
    Ok(None)
}

fn element(start: &BytesStart, decoder: Decoder) -> Result<Element, Box<dyn std::error::Error>> {
    let mut element = Element {
        name: String::from_utf8_lossy(start.local_name().as_ref()).into_owned(),
        ..Element::default()
    };
    for attribute in start.attributes() {
        let attribute = attribute?;
        let name = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
        if name != "xmlns" && !name.starts_with("xmlns:") {
            element.set(&name, attribute.decode_and_unescape_value(decoder)?);
        }
    }
    Ok(element)
}

/// The element by its newer name and form.
pub(super) fn renew(mut e: Element) -> Element {
    match e.name.as_str() {
        "danglingLine" => e.name = "boundaryLine".into(),
        "shunt" => e.name = "shuntCompensator".into(),
        _ => {}
    }
    match e.name.as_str() {
        "boundaryLine" => e.rename("ucteXnodeCode", "pairingKey"),
        "tieLine" => {
            e.rename("danglingLineId1", "boundaryLineId1");
            e.rename("danglingLineId2", "boundaryLineId2");
        }
        "shuntCompensator" => {
            e.rename("currentSectionCount", "sectionCount");
            if let Some(b) = e.take("bPerSection") {
                let mut model = Element {
                    name: "shuntLinearModel".into(),
                    ..Element::default()
                };
                model.set("bPerSection", b);
                if let Some(most) = e.take("maximumSectionCount") {
                    model.set("maximumSectionCount", most);
                }
                e.children.push(model);
            }
        }
        _ => {}
    }
    e
}

/// Makes the halves that tie lines have in them boundary lines of the network.
fn halves(network: &mut Element) {
    let mut made = Vec::new();
    for tie in &mut network.children {
        if tie.name == "network" {
            halves(tie);
        }
        if tie.name != "tieLine" || tie.get("boundaryLineId1").is_some() {
            continue;
        }
        let whole = std::mem::take(&mut tie.children);
        let of = tie.clone();
        let sum = |a: &str, b: &str| of.or(a, 0.0) + of.or(b, 0.0);
        let key = of.get("ucteXnodeCode").unwrap_or_default();
        let mut sides = ["1", "2"].map(|n| {
            let mut half = Element {
                name: "boundaryLine".into(),
                ..Element::default()
            };
            let id = of.get(&format!("id_{n}"));
            let id = id.map_or_else(|| format!("{} {n}", of.id()), str::to_string);
            half.set("id", &id);
            half.set("pairingKey", key);
            half.set("g", sum(&format!("g1_{n}"), &format!("g2_{n}")));
            half.set("b", sum(&format!("b1_{n}"), &format!("b2_{n}")));
            let names = [
                ("name", "name_"),
                ("fictitious", "fictitious_"),
                ("r", "r_"),
                ("x", "x_"),
                ("node", "node"),
                ("bus", "bus"),
                ("connectableBus", "connectableBus"),
                ("voltageLevelId", "voltageLevelId"),
                ("p", "p"),
                ("q", "q"),
            ];
            for (to, from) in names {
                if let Some(value) = of.get(&format!("{from}{n}")) {
                    half.set(to, value);
                }
            }
            half
        });
        for mut child in whole {
            match child.name.strip_suffix(['1', '2']).map(str::to_string) {
                Some(name) if name.ends_with("Limits") => {
                    let side = usize::from(child.name.ends_with('2'));
                    child.name = name;
                    sides[side].children.push(child);
                }
                _ => tie.children.push(child),
            }
        }
        let ids = [0, 1].map(|k| sides[k].id().to_string());
        tie.attributes
            .retain(|(name, _)| ["id", "name", "fictitious"].contains(&name.as_str()));
        tie.set("boundaryLineId1", &ids[0]);
        tie.set("boundaryLineId2", &ids[1]);
        made.extend(sides);
    }
    network.children.extend(made);
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str =
        r#"<?xml version="1.0"?><i:network xmlns:i="http://www.powsybl.org/schema/iidm/"#;

    fn read(version: &str, body: &str) -> Element {
        let text = format!("{HEAD}{version}\" id=\"n\">{body}</i:network>");
        parse(text.as_bytes()).unwrap().network
    }

    #[test]
    fn other_files_are_told() {
        for text in [
            "",
            "text",
            "<a/>",
            "<network id=\"n\"/>",
            "</a>",
            "<a xmlns=\"http://www.powsybl.org/schema/iidm/1_0\"/>",
        ] {
            let error = parse(text.as_bytes()).unwrap_err();
            assert!(matches!(error, IidmError::NotIidm), "{text}: {error}");
        }
        let text = format!("{HEAD}2_0\" id=\"n\"/>");
        let error = parse(text.as_bytes()).unwrap_err().to_string();
        assert_eq!(error, "IIDM version 2.0 is not read, only 1.x");
        let text = format!("{HEAD}1_0\" id=\"n\"><i:substation>");
        assert!(matches!(
            parse(text.as_bytes()).unwrap_err(),
            IidmError::Xml(_)
        ));
    }

    #[test]
    fn an_identifier_of_digits_stays_as_it_is() {
        for text in [
            "0012",
            "-01",
            "+5",
            "12345678901234567890",
            "NaN",
            "1 2",
            "A1",
            "",
        ] {
            assert_eq!(value_of(text), Value::Text(text.into()));
        }
        for (text, v) in [("0", 0.0), ("-0.5", -0.5), ("12", 12.0), ("1.0E-4", 1e-4)] {
            assert_eq!(value_of(text), Value::Number(v), "{text}");
        }
        let long = "0.33333333333333331";
        assert_eq!(value_of(long), Value::Number(1.0 / 3.0));
    }

    #[test]
    fn nesting_has_an_end() {
        let body = "<i:network>".repeat(200_000);
        let text = format!("{HEAD}1_0\" id=\"n\">{body}");
        assert!(matches!(
            parse(text.as_bytes()).unwrap_err(),
            IidmError::Unsupported(_)
        ));
    }

    #[test]
    fn older_names_are_brought_to_the_newer() {
        let n = read(
            "1_0",
            r#"<i:danglingLine id="d" ucteXnodeCode="X"/>
               <i:shunt id="s" bPerSection="1e-3" maximumSectionCount="3" currentSectionCount="2"/>"#,
        );
        assert_eq!(
            n.child("boundaryLine").unwrap().get("pairingKey"),
            Some("X")
        );
        let shunt = n.child("shuntCompensator").unwrap();
        assert_eq!(shunt.int("sectionCount"), Some(2));
        let model = shunt.child("shuntLinearModel").unwrap();
        assert_eq!(model.num("bPerSection"), Some(1e-3));
        assert_eq!(model.int("maximumSectionCount"), Some(3));
    }

    #[test]
    fn a_tie_line_in_one_piece_becomes_two_halves() {
        let n = read(
            "1_0",
            r#"<i:tieLine id="A + B" id_1="A" r_1="1" x_1="2" g1_1="0" g2_1="0" b1_1="3" b2_1="4"
                 id_2="B" r_2="5" x_2="6" b1_2="0" b2_2="0" ucteXnodeCode="X" bus1="P"
                 voltageLevelId1="V" node2="3" voltageLevelId2="W" p1="7">
                 <i:currentLimits2 permanentLimit="8"/></i:tieLine>"#,
        );
        let tie = n.child("tieLine").unwrap();
        assert_eq!(tie.get("boundaryLineId2"), Some("B"));
        let halves: Vec<&Element> = n.all("boundaryLine").collect();
        assert_eq!(halves[0].num("b"), Some(7.0));
        assert_eq!(halves[0].get("bus"), Some("P"));
        assert_eq!(halves[0].num("p"), Some(7.0));
        assert_eq!(halves[1].get("node"), Some("3"));
        assert!(halves[1].child("currentLimits").is_some());
        assert!(halves[0].children.is_empty());
    }

    #[test]
    fn a_row_has_what_is_inside_by_its_path() {
        let n = read(
            "1_0",
            r#"<i:extension id="G"><a:c xmlns:a="u" droop="4"><a:p v="1"/><a:p v="x"/><a:t>5</a:t></a:c></i:extension>"#,
        );
        let row = n.child("extension").unwrap().children[0].row();
        assert_eq!(
            row,
            [
                ("droop".to_string(), Value::Number(4.0)),
                ("p[1].v".to_string(), Value::Number(1.0)),
                ("p[2].v".to_string(), Value::Text("x".into())),
                ("t".to_string(), Value::Number(5.0)),
            ]
        );
    }
}
