//! Building a CGMES dataset object by object, for any source format.
//!
//! Every object is named by a key the source gives it (`bus:14`,
//! `branch:4-7:2`), and its mRID is a v5 UUID of the model's seed and that key:
//! converting the same case again gives the same mRIDs, so a DL layout, a
//! difference model or an edit saved against one conversion still matches the
//! next. Fields are set by their `Class.attr` key and checked against the
//! CGMES tables as they are set, so a misspelt one fails at once instead of
//! being written as an unknown element.

use std::collections::HashMap;

use cimmodel::base::{ClassDef, TypeRegistry};
use cimmodel::registry::type_registry;
use cimmodel::{CimDataset, Element, FieldValue};
use sha1::{Digest, Sha1};

use crate::Options;

/// Namespace of the converters' v5 UUIDs.
const UUID_NAMESPACE: [u8; 16] = [
    0x5c, 0x1f, 0x0e, 0x7a, 0x52, 0x3d, 0x4b, 0x9f, 0x8e, 0x21, 0x6a, 0xd4, 0x0b, 0x77, 0xc3, 0x19,
];

/// The CGMES profiles a conversion writes, in the order of their files.
pub const PROFILES: [&str; 4] = ["EQ", "SSH", "TP", "SV"];

/// As [`PROFILES`], with short-circuit data.
pub const SHORT_CIRCUIT: [&str; 5] = ["EQ", "SSH", "TP", "SV", "SC"];

/// The profiles of a model without a state: no SV.
pub const NO_STATE: [&str; 3] = ["EQ", "SSH", "TP"];

/// What a header says about the model, besides its profile.
#[derive(Clone, Debug)]
pub struct Header {
    /// `Model.created`, and `Model.scenarioTime` unless [`Header::scenario_time`] says.
    pub time: String,
    /// `Model.scenarioTime`, where it isn't [`Header::time`].
    pub scenario_time: Option<String>,
    pub description: String,
    pub modeling_authority_set: String,
}

impl Header {
    /// The header of a model made from a file of `format`, a word of its own.
    pub fn new(format: &str, description: String, options: &Options) -> Self {
        let time = options.time.clone();
        Self {
            time: time.unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string()),
            scenario_time: None,
            description,
            modeling_authority_set: format!("urn:cimoxide:import:{format}"),
        }
    }
}

/// What [`Builder::finish`] gives.
pub struct Finished {
    /// The model, with a `FullModel` for each profile.
    pub ds: CimDataset,
    /// The mRIDs of these `FullModel`s.
    pub models: Vec<String>,
}

pub struct Builder {
    pub ds: CimDataset,
    seed: String,
    /// The mRIDs that objects have from the source, by their keys.
    called: HashMap<String, String>,
    reg: &'static TypeRegistry,
}

/// Whether `text` is a UUID with its hyphens.
pub(crate) fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// A v5 UUID of `name` in [`UUID_NAMESPACE`], RFC 4122 section 4.3.
pub(crate) fn uuid_v5(name: &str) -> String {
    let mut h = Sha1::new();
    h.update(UUID_NAMESPACE);
    h.update(name.as_bytes());
    let d = h.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&d[..16]);
    b[6] = (b[6] & 0x0f) | 0x50;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

impl Builder {
    /// `seed` tells models apart: the case's name, so that two cases' buses
    /// numbered alike still get different mRIDs.
    pub fn new(seed: &str) -> Self {
        Self {
            ds: CimDataset::new(),
            seed: seed.to_string(),
            called: HashMap::new(),
            reg: type_registry(),
        }
    }

    /// The dataset key (`_` and the mRID) of the object `key` names. A key that
    /// is a UUID is the mRID, and one that goes on after a UUID with a colon is
    /// told by it alone, whatever the model is called: the source then has a
    /// lasting identifier, and what is made for its object has one too.
    pub fn id(&self, key: &str) -> String {
        if let Some(mrid) = self.called.get(key) {
            return format!("_{mrid}");
        }
        if key.get(..36).is_some_and(is_uuid) {
            match key.as_bytes().get(36) {
                None => return format!("_{key}"),
                Some(b':') => return format!("_{}", uuid_v5(key)),
                Some(_) => {}
            }
        }
        format!("_{}", uuid_v5(&format!("{}/{key}", self.seed)))
    }

    /// Gives the object that `key` will name the mRID `mrid`, which the source has
    /// for it and no other.
    pub fn call(&mut self, key: &str, mrid: &str) {
        self.called.insert(key.to_string(), mrid.to_string());
    }

    /// Whether [`call`](Self::call) gave what `key` names an mRID.
    pub fn is_called(&self, key: &str) -> bool {
        self.called.contains_key(key)
    }

    /// The class of the object `id`.
    pub fn class_of(&self, id: &str) -> &str {
        self.ds.entries[id].type_name()
    }

    fn class(&self, name: &str) -> &'static ClassDef {
        self.reg
            .by_type_name(name)
            .unwrap_or_else(|| panic!("CGMES has no class {name}"))
    }

    /// Adds an object of `class` with its mRID and name, and returns its id.
    pub fn add(&mut self, class: &str, key: &str, name: &str) -> String {
        let id = self.id(key);
        self.add_as(id, class, key, name)
    }

    /// Adds an object whose mRID is keyed in `seed` rather than in this
    /// model's: an object that two models converted apart share, such as a
    /// UCTE X-node on the border between two TSOs' files.
    pub fn add_shared(&mut self, seed: &str, class: &str, key: &str, name: &str) -> String {
        let id = format!("_{}", uuid_v5(&format!("{seed}/{key}")));
        self.add_as(id, class, key, name)
    }

    fn add_as(&mut self, id: String, class: &str, key: &str, name: &str) -> String {
        let class = self.class(class);
        assert!(
            !self.ds.entries.contains_key(&id),
            "two objects keyed {key}"
        );
        self.insert(id.clone(), Element::new(class, id.clone()));
        // The SV's classes are no IdentifiedObjects: they have neither.
        if self.reg.attr(class, "IdentifiedObject.mRID").is_none() {
            return id;
        }
        self.text(&id, "IdentifiedObject.mRID", &id[1..]);
        if !name.is_empty() {
            self.text(&id, "IdentifiedObject.name", name);
        }
        id
    }

    /// A new object into both of the dataset's maps. Not `CimDataset::set`,
    /// which looks for the id among every object of its type first: a model of
    /// thousands of buses has a hundred thousand terminals.
    fn insert(&mut self, id: String, element: Element) {
        self.ds
            .by_type
            .entry(element.type_name().to_string())
            .or_default()
            .push(id.clone());
        self.ds.entries.insert(id, element);
    }

    fn put(&mut self, id: &str, attr: &str, value: FieldValue) {
        let element = self
            .ds
            .entries
            .get_mut(id)
            .unwrap_or_else(|| panic!("no object {id}"));
        let def = self
            .reg
            .attr(element.class(), attr)
            .unwrap_or_else(|| panic!("{} has no attribute {attr}", element.type_name()));
        debug_assert!(
            def.used,
            "CGMES exchanges the other end of {attr}, and no file would have this one"
        );
        element.add_field(def.id, value);
    }

    pub fn text(&mut self, id: &str, attr: &str, value: &str) {
        self.put(id, attr, FieldValue::Text(value.to_string()));
    }

    /// A number as Rust writes an `f64`: the shortest text that reads back as
    /// the same value, never in exponent form.
    pub fn num(&mut self, id: &str, attr: &str, value: f64) {
        // `-0` reads oddly in a model and means the same.
        let value = if value == 0.0 { 0.0 } else { value };
        self.text(id, attr, &value.to_string());
    }

    pub fn int(&mut self, id: &str, attr: &str, value: i64) {
        self.text(id, attr, &value.to_string());
    }

    pub fn flag(&mut self, id: &str, attr: &str, value: bool) {
        self.text(id, attr, if value { "true" } else { "false" });
    }

    /// A reference to another object, by its id.
    pub fn link(&mut self, id: &str, attr: &str, target: &str) {
        self.put(id, attr, FieldValue::Resource(target.to_string()));
    }

    /// An enumeration value, `Type.value` (`WindingConnection.Y`).
    pub fn value(&mut self, id: &str, attr: &str, value: &str) {
        // `eu:LimitKind` and `eu:SVCControlMode` are tabled as classes, not
        // enumerations (see `cimmodel::convert`); the writer knows them.
        debug_assert!(
            self.reg
                .enum_value(self.class("IdentifiedObject"), value)
                .is_some()
                || value
                    .split_once('.')
                    .is_some_and(|(ty, _)| self.reg.by_type_name(ty).is_some()),
            "CGMES has no enumeration value {value}"
        );
        self.put(id, attr, FieldValue::Resource(value.to_string()));
    }

    /// `value` in the place of what the attribute has.
    pub fn set_num(&mut self, id: &str, attr: &str, value: f64) {
        self.clear(id, attr);
        self.num(id, attr, value);
    }

    /// As [`set_num`](Self::set_num).
    pub fn set_flag(&mut self, id: &str, attr: &str, value: bool) {
        self.clear(id, attr);
        self.flag(id, attr, value);
    }

    /// As [`set_num`](Self::set_num), of an enumeration.
    pub fn set_value(&mut self, id: &str, attr: &str, value: &str) {
        self.clear(id, attr);
        self.value(id, attr, value);
    }

    /// Takes away what the attribute has.
    pub fn clear(&mut self, id: &str, attr: &str) {
        let Some(element) = self.ds.entries.get_mut(id) else {
            return;
        };
        let held: Vec<FieldValue> = (element.fields().iter())
            .filter(|(key, _)| **key == attr)
            .flat_map(|(_, held)| held.values().map(|v| v.owned()).collect::<Vec<_>>())
            .collect();
        for value in held {
            element.remove_value(attr, &value);
        }
    }

    /// Leaves out what is of none of the profiles `codes`: the mappers set what
    /// they know, short-circuit data for one, whether or not the model has the
    /// profile for it.
    fn keep_only(&mut self, codes: &[&str]) {
        let within = |origins: &[&str]| origins.iter().any(|o| codes.contains(o));
        let CimDataset {
            entries, by_type, ..
        } = &mut self.ds;
        entries.retain(|_, e| e.type_name() == "FullModel" || within(e.class().origins));
        by_type.retain(|_, ids| {
            ids.retain(|id| entries.contains_key(id));
            !ids.is_empty()
        });
        for element in entries.values_mut() {
            if element.type_name() == "FullModel" {
                continue;
            }
            let class = element.class();
            let outside: Vec<(&'static str, FieldValue)> = (element.fields().iter())
                .filter(|(key, _)| {
                    let def = self.reg.attr(class, key);
                    def.is_some_and(|def| !within(def.origins))
                })
                .map(|(key, value)| (*key, value.clone()))
                .collect();
            for (key, held) in outside {
                for value in held.values() {
                    element.remove_value(key, &value.owned());
                }
            }
        }
    }

    /// The model with its headers, one per profile of `codes` ([`PROFILES`],
    /// [`SHORT_CIRCUIT`], [`NO_STATE`] or others); each depends on the one
    /// before it (SV on TP, TP on SSH, SSH on EQ), but SC, GL, DL, DY and PH on EQ.
    pub fn finish(mut self, header: &Header, codes: &[&str]) -> Finished {
        let profiles = self
            .reg
            .schema("cgmes")
            .expect("the CGMES family is registered")
            .profiles;
        let full_model = self.class("FullModel");
        let mut models = Vec::with_capacity(codes.len());
        let mut previous: Option<String> = None;
        let mut equipment: Option<String> = None;
        for &code in codes {
            let uri = profiles
                .iter()
                .find(|(c, _)| *c == code)
                .map(|(_, uri)| *uri)
                .unwrap_or_else(|| panic!("CGMES has no profile {code}"));
            let id = format!(
                "urn:uuid:{}",
                uuid_v5(&format!("{}/model:{code}", self.seed))
            );
            self.insert(id.clone(), Element::new(full_model, id.clone()));
            self.text(&id, "Model.profile", uri);
            self.text(&id, "Model.created", &header.time);
            self.text(
                &id,
                "Model.scenarioTime",
                header.scenario_time.as_deref().unwrap_or(&header.time),
            );
            self.text(&id, "Model.description", &header.description);
            self.text(
                &id,
                "Model.modelingAuthoritySet",
                &header.modeling_authority_set,
            );
            self.text(&id, "Model.version", "1");
            let beside = matches!(code, "SC" | "GL" | "DL" | "DY" | "PH");
            let on = if beside { &equipment } else { &previous };
            if let Some(on) = on {
                self.link(&id, "Model.DependentOn", on);
            }
            if code == "EQ" {
                equipment = Some(id.clone());
            }
            models.push(id.clone());
            previous = Some(id);
        }
        self.keep_only(codes);
        Finished {
            ds: self.ds,
            models,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuids_are_version_5_and_stable() {
        let a = uuid_v5("case14/bus:1");
        assert_eq!(a, uuid_v5("case14/bus:1"));
        assert_ne!(a, uuid_v5("case14/bus:2"));
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "5");
        assert!(matches!(&a[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn a_uuid_as_a_key_is_the_mrid() {
        let uuid = "3a3b27be-b18b-4385-b557-6735d733baf0";
        let (mut a, b) = (Builder::new("a"), Builder::new("b"));
        assert_eq!(a.id(uuid), format!("_{uuid}"));
        let terminal = format!("{uuid}:t1");
        assert_eq!(a.id(&terminal), b.id(&terminal));
        assert_ne!(a.id(&format!("{uuid}x")), b.id(&format!("{uuid}x")));
        a.call(&terminal, "18993b11-2966-4bce-bab9-d86103f83b53");
        assert_eq!(a.id(&terminal), "_18993b11-2966-4bce-bab9-d86103f83b53");
    }

    #[test]
    #[should_panic(expected = "has no attribute ACLineSegment.rr")]
    fn a_misspelt_attribute_fails_at_once() {
        let mut b = Builder::new("t");
        let id = b.add("ACLineSegment", "l", "L");
        b.num(&id, "ACLineSegment.rr", 1.0);
    }
}
