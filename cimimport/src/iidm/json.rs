//! Reading IIDM's JSON (`.jiidm`): the same elements as in the XML, written
//! another way.
//!
//! - An object is an element called by its key, and one in an array is called by
//!   the singular of the array's key ([`singular`]).
//! - What is no object is an attribute, but `content` is the element's text. An
//!   array of such values is one attribute, with commas between.
//! - The version is an attribute of the network, those of the extensions are a
//!   list. No other key has to be known.

use std::borrow::Cow;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use super::parse::{Element, File, IidmError, renew, whole};

/// Any JSON, with the keys of an object in the file's order.
enum Json {
    /// A value as the XML would have it. `null` is none.
    Value(Option<String>),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(Any)
    }
}

struct Any;

impl<'de> Visitor<'de> for Any {
    type Value = Json;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Json, E> {
        Ok(Json::Value(None))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Json, E> {
        Ok(Json::Value(Some(v.to_string())))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Json, E> {
        Ok(Json::Value(Some(v.to_string())))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Json, E> {
        Ok(Json::Value(Some(v.to_string())))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Json, E> {
        Ok(Json::Value(Some(v.to_string())))
    }

    fn visit_str<E>(self, v: &str) -> Result<Json, E> {
        Ok(Json::Value(Some(v.to_string())))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut from: A) -> Result<Json, A::Error> {
        let mut all = Vec::new();
        while let Some(one) = from.next_element()? {
            all.push(one);
        }
        Ok(Json::Array(all))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut from: A) -> Result<Json, A::Error> {
        let mut all = Vec::new();
        while let Some(one) = from.next_entry()? {
            all.push(one);
        }
        Ok(Json::Object(all))
    }
}

/// What the XML calls each element of the array `name`: `buses` are each a
/// `bus`, and `operationalLimitsGroups1` an `operationalLimitsGroup1`.
fn singular(name: &str) -> Cow<'_, str> {
    match name {
        "fictitiousInjections" => return "inj".into(),
        "lineCouplings" => return "mutualCoupling".into(),
        _ => {}
    }
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let side = &name[stem.len()..];
    if let Some(stem) = stem.strip_suffix("ies") {
        return format!("{stem}y{side}").into();
    }
    let hissing = ["ses", "ches"].iter().any(|end| stem.ends_with(end));
    let end = if hissing { "es" } else { "s" };
    match stem.strip_suffix(end) {
        Some(stem) => format!("{stem}{side}").into(),
        None => name.into(),
    }
}

/// A value of a list as the XML has it, which is as in CSV.
fn quoted(text: String) -> String {
    match text.contains([',', '"', '\n', '\r']) {
        true => format!("\"{}\"", text.replace('"', "\"\"")),
        false => text,
    }
}

/// The element `name` of what an object has.
fn element(name: &str, fields: Vec<(String, Json)>) -> Element {
    let mut e = Element {
        name: name.into(),
        ..Element::default()
    };
    for (key, value) in fields {
        match value {
            Json::Value(None) => {}
            Json::Value(Some(text)) if key == "content" => e.text = text,
            Json::Value(Some(text)) => e.attributes.push((key, text)),
            Json::Object(fields) => e.children.push(element(&key, fields)),
            Json::Array(all) => {
                let mut values = Vec::new();
                for one in all {
                    match one {
                        Json::Object(fields) => {
                            e.children.push(element(&singular(&key), fields));
                        }
                        Json::Value(Some(text)) => values.push(quoted(text)),
                        _ => {}
                    }
                }
                if !values.is_empty() {
                    e.attributes.push((key, values.join(",")));
                }
            }
        }
    }
    renew(e)
}

/// Whether a file is JSON, by how it begins.
pub fn is_json(text: &str) -> bool {
    text.trim_start().starts_with('{')
}

pub fn parse(text: &str) -> Result<File, IidmError> {
    let all = serde_json::from_str(text).map_err(|e| IidmError::Json(e.to_string()))?;
    let Json::Object(fields) = all else {
        return Err(IidmError::NotIidm);
    };
    let mut network = element("network", fields);
    // What makes it a network and no other JSON.
    let version = network.take("version");
    let version = version.filter(|_| ["id", "caseDate"].iter().all(|k| network.get(k).is_some()));
    network.children.retain(|e| e.name != "extensionVersion");
    whole(&version.ok_or(IidmError::NotIidm)?, network)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_array_is_called_after_what_is_in_it() {
        for (many, one) in [
            ("buses", "bus"),
            ("switches", "switch"),
            ("aliases", "alias"),
            ("batteries", "battery"),
            ("properties", "property"),
            ("fictitiousInjections", "inj"),
            ("operationalLimitsGroups2", "operationalLimitsGroup2"),
            ("lines", "line"),
        ] {
            assert_eq!(singular(many), one);
        }
    }

    #[test]
    fn other_json_is_told() {
        let of = |text: &str| parse(text).unwrap_err();
        assert!(matches!(of("{"), IidmError::Json(_)));
        assert!(matches!(of("{}"), IidmError::NotIidm));
        assert!(matches!(of(r#"{"version": "1.12"}"#), IidmError::NotIidm));
        let text = r#"{"version": "2.0", "id": "n", "caseDate": "2026-01-02T03:04:05Z"}"#;
        assert_eq!(
            of(text).to_string(),
            "IIDM version 2.0 is not read, only 1.x"
        );
        let deep = "[".repeat(200_000);
        assert!(matches!(of(&format!("{{\"a\":{deep}")), IidmError::Json(_)));
    }

    #[test]
    fn values_are_attributes_or_text() {
        let text = r#"{"version": "1.19", "extensionVersions": [{"extensionName": "x", "version": "1.0"}],
            "id": "n", "caseDate": "2026-01-02T03:04:05Z", "none": null,
            "nodes": [1, 2], "names": ["a", "b,\"c"], "aliases": [{"type": "t", "content": "A"}], "max": 1.0E4}"#;
        let File { minor, network } = parse(text).unwrap();
        assert_eq!(minor, 19);
        assert_eq!(network.get("nodes"), Some("1,2"));
        assert_eq!(network.get("names"), Some(r#"a,"b,""c""#));
        assert_eq!(network.num("max"), Some(10000.0));
        assert_eq!(network.get("none"), None);
        let [alias] = &network.children[..] else {
            panic!("{:?}", network.children);
        };
        assert_eq!((alias.name.as_str(), alias.text.as_str()), ("alias", "A"));
    }
}
