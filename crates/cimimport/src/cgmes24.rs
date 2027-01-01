//! CGMES 2.4.15 into CGMES 3.0: a model set's files, each into one or more of
//! 3.0's ([`crate::cgmes24()`]).
//!
//! Unlike the other sources this one is CGMES already, so the objects keep
//! their mRIDs and the files their headers. Most of the two versions' classes
//! and attributes have the same names; what is here is the rest: what moved to
//! another profile, was renamed, changed its unit, or became required. An
//! attribute 3.0 has no place for is found by comparing what was read with
//! what was written ([`lost`]), so nothing goes missing without a note.

use std::collections::{BTreeMap, HashMap, HashSet};

use cimmodel::base::ClassDef;
use cimmodel::convert::dataset_to_xml_for_profile;
use cimmodel::registry::type_registry;
use cimmodel::{CimDataset, Element, FieldValue};

use crate::build::uuid_v5;
use crate::source::Value;
use crate::{Converted, SourceData, SourceRecord};

/// Why a set was not converted.
#[derive(Debug)]
pub struct Cgmes24Error(pub String);

impl std::fmt::Display for Cgmes24Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Cgmes24Error {}

impl Cgmes24Error {
    pub(crate) fn other_tables() -> Self {
        Cgmes24Error(crate::OTHER_TABLES.to_string())
    }
}

/// 2.4.15's profiles, by the name in `http://entsoe.eu/CIM/<name>/<version>`,
/// and 3.0's that take their content. `TopologyBoundary` has no successor
/// ([`boundary_topology`]).
const PROFILES: [(&str, &str); 12] = [
    ("EquipmentCore", "EQ"),
    ("EquipmentOperation", "OP"),
    ("EquipmentShortCircuit", "SC"),
    ("EquipmentBoundary", "EQBD"),
    ("EquipmentBoundaryOperation", "EQBD"),
    ("SteadyStateHypothesis", "SSH"),
    ("Topology", "TP"),
    ("TopologyBoundary", BOUNDARY_TOPOLOGY),
    ("StateVariables", "SV"),
    ("DiagramLayout", "DL"),
    ("GeographicalLocation", "GL"),
    ("Dynamics", "DY"),
];

/// Limits, whose `value` the 3.0 EQ calls `normalValue`, `value` being SSH's.
const LIMITS: [&str; 4] = [
    "ActivePowerLimit",
    "ApparentPowerLimit",
    "CurrentLimit",
    "VoltageLimit",
];

/// A node's boundary data, on `ConnectivityNode` and `TopologicalNode` in
/// 2.4.15 and on `BoundaryPoint` in 3.0.
const BOUNDARY: [&str; 6] = [
    "fromEndIsoCode",
    "fromEndName",
    "fromEndNameTso",
    "toEndIsoCode",
    "toEndName",
    "toEndNameTso",
];

/// The code of 2.4.15's `TopologyBoundary`, until its content has moved.
const BOUNDARY_TOPOLOGY: &str = "TPBD";

const MRID: &str = "IdentifiedObject.mRID";

/// One file of the set.
struct File {
    name: String,
    ds: CimDataset,
    /// The 3.0 profiles its header declares, the one that keeps the header's
    /// id first.
    codes: Vec<&'static str>,
}

impl File {
    fn has(&self, code: &str) -> bool {
        self.codes.contains(&code)
    }

    fn header(&self) -> Option<&Element> {
        self.ds
            .entries
            .values()
            .find(|e| e.type_name() == "FullModel")
    }

    /// The ids of the elements `keep` accepts, in order.
    fn ids(&self, keep: impl Fn(&Element) -> bool) -> Vec<String> {
        let mut ids: Vec<String> = self
            .ds
            .entries
            .values()
            .filter(|e| keep(e))
            .map(|e| e.mrid().to_string())
            .collect();
        ids.sort_unstable();
        ids
    }

    fn text(&mut self, id: &str, key: &'static str, value: impl ToString) {
        set(&mut self.ds, id, key, FieldValue::Text(value.to_string()));
    }

    fn value(&mut self, id: &str, key: &'static str, value: &str) {
        set(
            &mut self.ds,
            id,
            key,
            FieldValue::Resource(value.to_string()),
        );
    }
}

/// Set `key`, replacing what it holds.
fn set(ds: &mut CimDataset, id: &str, key: &str, value: FieldValue) {
    take(ds, id, key);
    if let Some(e) = ds.entries.get_mut(id) {
        e.add_field(cimmodel::base::intern(key), value);
    }
}

/// Remove `key` and give what it held.
fn take(ds: &mut CimDataset, id: &str, key: &str) -> Option<FieldValue> {
    let e = ds.entries.get_mut(id)?;
    let held = e.get(key)?.clone();
    for v in held.values() {
        e.remove_value(key, &v.owned());
    }
    Some(held)
}

fn number(value: &FieldValue) -> Option<f64> {
    match value {
        FieldValue::Text(t) => t.trim().parse().ok(),
        _ => None,
    }
}

/// Add an object unless `ds` has it. Not `CimDataset::set`, which searches
/// every object of its type first.
fn add(ds: &mut CimDataset, id: &str, class: &'static ClassDef) {
    if !ds.entries.contains_key(id) {
        ds.by_type
            .entry(class.qualified.to_string())
            .or_default()
            .push(id.to_string());
        ds.entries
            .insert(id.to_string(), Element::new(class, id.to_string()));
    }
}

fn is_a(e: &Element, class: &str) -> bool {
    type_registry()
        .chain(e.class())
        .iter()
        .any(|c| c.local == class)
}

/// `fields` of the object `id` of `class`, which stays in the model.
fn of_object(class: &str, id: &str, fields: Vec<(String, FieldValue)>) -> SourceRecord {
    let fields = fields.into_iter().map(|(key, v)| (key, value_of(&v)));
    SourceRecord::new(class, id, fields.collect()).at([id])
}

/// The text of a field; of one that is there more than once, all of them.
fn value_of(value: &FieldValue) -> Value {
    let texts: Vec<&str> = value
        .values()
        .map(|v| match v {
            cimmodel::base::Value::Text(t) | cimmodel::base::Value::Resource(t) => t,
        })
        .collect();
    Value::Text(texts.join(" "))
}

/// A whole object, which has no place in the model.
fn kept_object(id: &str, e: &Element) -> Option<SourceRecord> {
    let mut fields: Vec<_> = (e.fields().iter())
        .map(|(key, v)| (key.to_string(), value_of(v)))
        .collect();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    let record = SourceRecord::new(e.local_name(), id, fields);
    (!record.fields.is_empty()).then_some(record)
}

/// What the conversion did, and how often.
#[derive(Default)]
struct Notes {
    counts: BTreeMap<String, usize>,
    lost: Vec<SourceRecord>,
}

impl Notes {
    fn count(&mut self, what: impl Into<String>, n: usize) {
        if n > 0 {
            *self.counts.entry(what.into()).or_default() += n;
        }
    }

    /// Counts one more object `what` is of, with what it lost; nothing if that
    /// is nothing.
    fn lose(&mut self, what: impl Into<String>, record: SourceRecord) {
        if !record.fields.is_empty() {
            self.count(what, 1);
            self.lost.push(record);
        }
    }

    fn lines(&self) -> Vec<String> {
        self.counts
            .iter()
            .map(|(what, n)| format!("{what}: {n}"))
            .collect()
    }
}

pub fn convert(files: &[(&str, &str)]) -> Result<Converted, Cgmes24Error> {
    let mut notes = Notes::default();
    let mut set = Vec::new();
    for (name, text) in files {
        if let Some(file) = read(name, text)? {
            set.push(file);
        } else {
            notes.count("Files of the dynamics profile left out", 1);
        }
    }
    if set.is_empty() {
        return Err(Cgmes24Error("no CGMES 2.4.15 file to convert".into()));
    }
    let mut whole = CimDataset::new();
    for f in &set {
        whole.merge(f.ds.clone());
    }

    for at in 0..set.len() {
        let hypothesis = partner(&set, at, "SSH");
        let state = partner(&set, at, "SV");
        mrids(&mut set[at]);
        boundary_points(&mut set[at], &whole, &mut notes);
        if set[at].has("EQ") {
            sequence_numbers(&mut set[at], &whole, &mut notes);
            limit_types(&mut set[at], &mut notes);
            limit_sets(&mut set[at], &whole, &mut notes);
            machine_impedances(&mut set[at], &whole, &mut notes);
            transformer_impedances(&mut set[at], &mut notes);
            dc_lines(&mut set[at], &mut notes);
            base_voltages(&mut set[at], &whole, &mut notes);
            load_responses(&mut set[at], &mut notes);
            into_hypothesis(&mut set, at, hypothesis, &mut notes);
            if let Some(state) = state {
                switch_states(&mut set, at, state, &whole, &mut notes);
            }
        }
        if set[at].has("SSH") {
            unused_targets(&mut set[at], &whole, &mut notes);
        }
    }
    topology_on_hypothesis(&mut set);
    boundary_topology(&mut set, &mut notes);

    let mut out = Vec::new();
    let mut names = HashSet::new();
    let mut models = Vec::new();
    for file in &set {
        models.extend(write(file, &mut out, &mut names, &mut notes)?);
    }
    let lines = notes.lines();
    // The data are kept in maps: by object, so that each run gives the same.
    let mut records = notes.lost;
    records.sort_by(|a, b| {
        let key = |r: &SourceRecord| (r.table.clone(), r.key.clone(), r.fields[0].0.clone());
        key(a).cmp(&key(b))
    });
    // One record for all of an object, whatever took its attributes, and
    // whichever of the files they are in.
    records.dedup_by(|next, first| {
        let same =
            (&next.table, &next.key, &next.objects) == (&first.table, &first.key, &first.objects);
        if same {
            for field in std::mem::take(&mut next.fields) {
                if !first.fields.contains(&field) {
                    first.fields.push(field);
                }
            }
        }
        same
    });
    Ok(Converted {
        files: out,
        notes: lines,
        models,
        source: SourceData {
            records,
            ..SourceData::of("cgmes24")
        },
    })
}

/// A file decoded, `None` for one of the dynamics profile.
fn read(name: &str, text: &str) -> Result<Option<File>, Cgmes24Error> {
    let error = |what: String| Cgmes24Error(format!("{name}: {what}"));
    let ds = CimDataset::decode_str(text).map_err(|e| error(e.to_string()))?;
    if !ds.differences.is_empty() || ds.by_type.contains_key("DifferenceModel") {
        return Err(error(
            "a difference model; convert the full models it applies to".into(),
        ));
    }
    let mut file = File {
        name: name.to_string(),
        ds,
        codes: Vec::new(),
    };
    let profiles: Vec<String> = file
        .header()
        .and_then(|h| h.get("Model.profile"))
        .map(|p| {
            p.values()
                .filter_map(|v| match v {
                    cimmodel::base::Value::Text(t) => Some(t.trim().to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    for uri in &profiles {
        let code = uri
            .strip_prefix("http://entsoe.eu/CIM/")
            .and_then(|rest| rest.split('/').next())
            .and_then(|p| PROFILES.iter().find(|(old, _)| *old == p))
            .map(|(_, code)| *code);
        match code {
            Some(code) if !file.codes.contains(&code) => file.codes.push(code),
            Some(_) => {}
            None => {
                return Err(error(format!(
                    "declares {uri}, which is no CGMES 2.4.15 profile"
                )));
            }
        }
    }
    if file.codes.is_empty() {
        return Err(error("has no header that names its profile".into()));
    }
    if file.codes == ["DY"] {
        return Ok(None);
    }
    file.codes.sort_by_key(|c| {
        ["EQ", "EQBD", "TP", "SSH", "SV", "DL", "GL"]
            .iter()
            .position(|k| k == c)
            .unwrap_or(usize::MAX)
    });
    // How the file wrote its names, which the writer would repeat: CIM16's
    // namespace. The prefixes it bound go the same way.
    file.ds.type_ns.clear();
    file.ds.field_forms.clear();
    file.ds.prefixes.clear();
    Ok(Some(file))
}

/// The ids `Model.DependentOn` names.
fn dependencies(file: &File) -> Vec<String> {
    let held = file.header().and_then(|h| h.get("Model.DependentOn"));
    held.into_iter()
        .flat_map(|d| d.values())
        .map(|v| match v {
            cimmodel::base::Value::Resource(r) | cimmodel::base::Value::Text(r) => r.to_string(),
        })
        .collect()
}

/// The file of profile `code` that goes with EQ file `at`: itself if it is
/// both, else the one that depends on it, else the one of its authority, else
/// the only one.
fn partner(set: &[File], at: usize, code: &str) -> Option<usize> {
    if set[at].has(code) {
        return Some(at);
    }
    let with: Vec<usize> = (0..set.len()).filter(|&i| set[i].has(code)).collect();
    let header = set[at].header()?;
    let id = header.mrid().to_string();
    let authority = |h: &Element| h.get_str("Model.modelingAuthoritySet").map(str::to_string);
    let own = authority(header);
    let depends = with.iter().find(|&&i| dependencies(&set[i]).contains(&id));
    let same = || {
        with.iter()
            .find(|&&i| own.is_some() && set[i].header().and_then(authority) == own)
    };
    let only = || {
        let one = with.len() == 1 && set.iter().filter(|f| f.has("EQ")).count() == 1;
        with.first().filter(|_| one)
    };
    depends.or_else(same).or_else(only).copied()
}

/// 3.0 requires the mRID as an attribute too; 2.4.15 may leave it to `rdf:ID`.
fn mrids(file: &mut File) {
    let reg = type_registry();
    for id in
        file.ids(|e| e.defined() && e.get(MRID).is_none() && reg.attr(e.class(), MRID).is_some())
    {
        let bare = id.strip_prefix("urn:uuid:").unwrap_or(&id);
        let bare = bare.strip_prefix('_').unwrap_or(bare).to_string();
        file.text(&id, MRID, bare);
    }
}

/// `BoundaryPoint`s from the boundary data of the connectivity nodes. A
/// topological node has the same data in 2.4.15: it fills what the
/// connectivity node leaves out, and is dropped there.
fn boundary_points(file: &mut File, whole: &CimDataset, notes: &mut Notes) {
    let class = type_registry()
        .by_type_name("BoundaryPoint")
        .expect("CGMES has BoundaryPoint");
    for id in file.ids(|e| e.type_name() == "ConnectivityNode") {
        let is_point = take(&mut file.ds, &id, "ConnectivityNode.boundaryPoint")
            == Some(FieldValue::Text("true".into()));
        let node = whole
            .entries
            .get(&id)
            .and_then(|n| n.get_ref("ConnectivityNode.TopologicalNode"))
            .and_then(|t| whole.entries.get(t));
        let mut found = Vec::new();
        for field in BOUNDARY {
            let own = take(&mut file.ds, &id, &format!("ConnectivityNode.{field}"));
            let value = own.or_else(|| node?.get(&format!("TopologicalNode.{field}")).cloned());
            found.extend(value.map(|v| (field, v)));
        }
        if !is_point {
            continue;
        }
        let point = format!("_{}", uuid_v5(&format!("cgmes24/boundary point:{id}")));
        add(&mut file.ds, &point, class);
        file.text(&point, MRID, &point[1..]);
        file.value(&point, "BoundaryPoint.ConnectivityNode", &id);
        for (field, value) in found {
            set(
                &mut file.ds,
                &point,
                &format!("BoundaryPoint.{field}"),
                value,
            );
        }
        for key in [
            "IdentifiedObject.name",
            "IdentifiedObject.description",
            "IdentifiedObject.shortName",
            "IdentifiedObject.energyIdentCodeEic",
        ] {
            if let Some(v) = file.ds.entries[&id].get(key).cloned() {
                set(&mut file.ds, &point, key, v);
            }
        }
        notes.count("Boundary points made from boundary nodes", 1);
    }

    let mut with_node: HashSet<&str> = HashSet::new();
    for e in whole.entries.values() {
        with_node.extend(e.get_ref("ConnectivityNode.TopologicalNode"));
    }
    for id in file.ids(|e| e.type_name() == "TopologicalNode") {
        let is_point = take(&mut file.ds, &id, "TopologicalNode.boundaryPoint")
            == Some(FieldValue::Text("true".into()));
        let mut had = Vec::new();
        for field in BOUNDARY {
            let key = format!("TopologicalNode.{field}");
            had.extend(take(&mut file.ds, &id, &key).map(|v| (key, v)));
        }
        if is_point && !with_node.contains(id.as_str()) {
            had.push((
                "TopologicalNode.boundaryPoint".into(),
                FieldValue::Text("true".into()),
            ));
            notes.lose(
                "Boundary data of topological nodes left out, as 3.0 has it at connectivity nodes and there is none",
                of_object("TopologicalNode", &id, had),
            );
        }
    }
}

/// `ACDCTerminal.sequenceNumber`, required in 3.0: a transformer's from the
/// winding at the terminal, else the first one free.
fn sequence_numbers(file: &mut File, whole: &CimDataset, notes: &mut Notes) {
    const NUMBER: &str = "ACDCTerminal.sequenceNumber";
    const EQUIPMENT: [&str; 3] = [
        "Terminal.ConductingEquipment",
        "DCTerminal.DCConductingEquipment",
        "ACDCConverterDCTerminal.DCConductingEquipment",
    ];
    let missing = file.ids(|e| is_a(e, "ACDCTerminal") && e.get(NUMBER).is_none());
    let of = |e: &Element| {
        EQUIPMENT
            .iter()
            .find_map(|k| e.get_ref(k))
            .map(str::to_string)
    };
    let mut taken: HashMap<String, HashSet<usize>> = HashMap::new();
    let mut count: HashMap<String, usize> = HashMap::new();
    let mut winding: HashMap<String, usize> = HashMap::new();
    for e in whole.entries.values() {
        if let Some(equipment) = of(e) {
            *count.entry(equipment.clone()).or_default() += 1;
            if let Some(n) = e.get_f64(NUMBER) {
                taken.entry(equipment).or_default().insert(n as usize);
            }
        }
        if let (Some(terminal), Some(n)) = (
            e.get_ref("TransformerEnd.Terminal"),
            e.get_f64("TransformerEnd.endNumber"),
        ) {
            winding.insert(terminal.to_string(), n as usize);
        }
    }
    for id in missing {
        let Some(equipment) = of(&file.ds.entries[&id]) else {
            continue;
        };
        let several = count[&equipment] > 1;
        let taken = taken.entry(equipment).or_default();
        let given = winding.get(&id).copied().filter(|n| !taken.contains(n));
        if several && given.is_none() {
            notes.count(
                "Terminals numbered in no particular order, as the source has no sequenceNumber",
                1,
            );
        }
        let n = given.unwrap_or_else(|| (1..).find(|n| !taken.contains(n)).expect("endless"));
        taken.insert(n);
        file.text(&id, NUMBER, n);
    }

    // 2.4.15 lets a busbar's only terminal be number 2; 3.0 counts from 1.
    let mut numbered: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
    for e in file.ds.entries.values() {
        if let (Some(equipment), Some(n)) = (of(e), e.get_f64(NUMBER)) {
            numbered
                .entry(equipment)
                .or_default()
                .push((n as i64, e.mrid().to_string()));
        }
    }
    for terminals in numbered.values_mut() {
        terminals.sort_unstable();
        let unique = terminals.windows(2).all(|w| w[0].0 != w[1].0);
        if unique && terminals[0].0 == 1 {
            continue;
        }
        for (i, (_, id)) in terminals.iter().enumerate() {
            file.text(id, NUMBER, i + 1);
        }
        notes.count("Equipment whose terminals are numbered anew, from 1", 1);
    }
}

/// Equipment in a voltage level has that level's base voltage, and in 3.0 no
/// own one.
fn base_voltages(file: &mut File, whole: &CimDataset, notes: &mut Notes) {
    const BASE: &str = "ConductingEquipment.BaseVoltage";
    let level = |e: &Element| {
        let container = whole
            .entries
            .get(e.get_ref("Equipment.EquipmentContainer")?)?;
        let level = match container.get_ref("Bay.VoltageLevel") {
            Some(level) => whole.entries.get(level)?,
            None => container,
        };
        level.get_ref("VoltageLevel.BaseVoltage")
    };
    for id in file.ids(|e| e.get_ref(BASE).is_some() && e.get_ref(BASE) == level(e)) {
        take(&mut file.ds, &id, BASE);
        notes.count(
            "Base voltages of equipment left out, being those of its voltage level",
            1,
        );
    }
}

/// The exponents of a load response that does not use them: 3.0 allows only
/// those of the model `exponentModel` chooses.
fn load_responses(file: &mut File, notes: &mut Notes) {
    let unused = |e: &Element| {
        e.type_name() == "LoadResponseCharacteristic"
            && e.get_bool("LoadResponseCharacteristic.exponentModel") == Some(false)
    };
    for id in file.ids(unused) {
        let mut had = Vec::new();
        for key in [
            "LoadResponseCharacteristic.pVoltageExponent",
            "LoadResponseCharacteristic.qVoltageExponent",
            "LoadResponseCharacteristic.pFrequencyExponent",
            "LoadResponseCharacteristic.qFrequencyExponent",
        ] {
            had.extend(take(&mut file.ds, &id, key).map(|v| (key.to_string(), v)));
        }
        notes.lose(
            "Load responses by coefficients whose exponents are left out",
            of_object("LoadResponseCharacteristic", &id, had),
        );
    }
}

/// Targets in an SSH file that nothing uses, and 3.0 does not allow: the
/// deadband of a continuous control, the voltage of an injection that does not
/// regulate.
fn unused_targets(file: &mut File, whole: &CimDataset, notes: &mut Notes) {
    let continuous = |e: &Element| {
        is_a(e, "RegulatingControl") && e.get_bool("RegulatingControl.discrete") == Some(false)
    };
    for id in file.ids(continuous) {
        const KEY: &str = "RegulatingControl.targetDeadband";
        let had = take(&mut file.ds, &id, KEY).map(|v| (KEY.to_string(), v));
        let class = file.ds.entries[&id].type_name();
        notes.lose(
            "Deadbands of continuous controls left out",
            of_object(class, &id, had.into_iter().collect()),
        );
    }
    for id in file.ids(|e| e.type_name() == "EquivalentInjection") {
        let capable = whole.entries[&id].get_bool("EquivalentInjection.regulationCapability");
        let status = file.ds.entries[&id].get_bool("EquivalentInjection.regulationStatus");
        if capable == Some(false) && status != Some(true) {
            let mut had = Vec::new();
            for key in [
                "EquivalentInjection.regulationStatus",
                "EquivalentInjection.regulationTarget",
            ] {
                had.extend(take(&mut file.ds, &id, key).map(|v| (key.to_string(), v)));
            }
            notes.lose(
                "Injections that cannot regulate, whose voltage target is left out",
                of_object("EquivalentInjection", &id, had),
            );
        }
    }
}

/// An `SvSwitch` for each switch of EQ file `at`, which 3.0's SV requires: the
/// position the SSH file gives, or the normal one.
fn switch_states(set: &mut [File], at: usize, state: usize, whole: &CimDataset, notes: &mut Notes) {
    let class = type_registry()
        .by_type_name("SvSwitch")
        .expect("CGMES has SvSwitch");
    for id in set[at].ids(|e| is_a(e, "Switch")) {
        let switch = &whole.entries[&id];
        let open = switch
            .get_bool("Switch.open")
            .or_else(|| switch.get_bool("Switch.normalOpen"));
        let Some(open) = open else { continue };
        let own = format!("_{}", uuid_v5(&format!("cgmes24/state:{id}")));
        add(&mut set[state].ds, &own, class);
        set[state].value(&own, "SvSwitch.Switch", &id);
        set[state].text(&own, "SvSwitch.open", open);
        notes.count("Switch states made from the switches' positions", 1);
    }
}

/// A TP file depends on SSH in 3.0, where it depended on EQ in 2.4.15.
fn topology_on_hypothesis(set: &mut [File]) {
    let ssh_of: HashMap<String, String> = (0..set.len())
        .filter(|&i| set[i].has("EQ"))
        .filter_map(|i| {
            let ssh = partner(set, i, "SSH").filter(|&s| s != i)?;
            Some((
                set[i].header()?.mrid().to_string(),
                set[ssh].header()?.mrid().to_string(),
            ))
        })
        .collect();
    for file in set.iter_mut().filter(|f| f.has("TP") && !f.has("SSH")) {
        let on: Vec<String> = dependencies(file)
            .into_iter()
            .map(|d| ssh_of.get(&d).cloned().unwrap_or(d))
            .collect();
        depend_on(file, &on);
    }
}

fn depend_on(file: &mut File, on: &[String]) {
    const KEY: &str = "Model.DependentOn";
    let Some(id) = file.header().map(|h| h.mrid().to_string()) else {
        return;
    };
    take(&mut file.ds, &id, KEY);
    let mut seen = HashSet::new();
    if let Some(header) = file.ds.entries.get_mut(&id) {
        for d in on.iter().filter(|d| seen.insert(d.as_str())) {
            header.add_field(KEY, FieldValue::Resource(d.clone()));
        }
    }
}

/// 3.0 has no boundary topology: each TP file holds the boundary nodes it
/// uses, as ENTSO-E's own 3.0 models do.
fn boundary_topology(set: &mut Vec<File>, notes: &mut Notes) {
    const NODE: &str = "ConnectivityNode.TopologicalNode";
    let mut nodes: BTreeMap<String, Element> = BTreeMap::new();
    let mut connectivity: BTreeMap<String, Element> = BTreeMap::new();
    let mut gone = HashSet::new();
    for file in set.iter_mut().filter(|f| f.has(BOUNDARY_TOPOLOGY)) {
        for id in file.ids(|e| e.type_name() == "TopologicalNode") {
            nodes.extend(file.ds.remove(&id).map(|e| (id, e)));
        }
        for id in file.ids(|e| e.get(NODE).is_some()) {
            let mut e = Element::new(file.ds.entries[&id].class(), id.clone());
            e.mark_described();
            e.add_field(
                cimmodel::base::intern(NODE),
                take(&mut file.ds, &id, NODE).expect("just found"),
            );
            connectivity.insert(id, e);
        }
        file.codes.retain(|c| *c != BOUNDARY_TOPOLOGY);
        if file.codes.is_empty() {
            gone.extend(file.header().map(|h| h.mrid().to_string()));
        }
    }
    if nodes.is_empty() && gone.is_empty() {
        return;
    }
    set.retain(|f| !f.codes.is_empty());

    let refers = |e: &Element, to: &mut HashSet<String>| {
        for value in e.fields().values() {
            for v in value.values() {
                if let cimmodel::base::Value::Resource(r) = v
                    && nodes.contains_key(r)
                {
                    to.insert(r.to_string());
                }
            }
        }
    };
    let mut placed: HashSet<String> = HashSet::new();
    let mut elsewhere: HashSet<String> = HashSet::new();
    let mut per_file: Vec<(usize, HashSet<String>)> = Vec::new();
    for (i, file) in set.iter().enumerate() {
        let mut used = HashSet::new();
        for e in file.ds.entries.values() {
            refers(e, &mut used);
        }
        if file.has("TP") {
            placed.extend(used.iter().cloned());
            per_file.push((i, used));
        } else {
            elsewhere.extend(used);
        }
    }
    if let Some((_, first)) = per_file.first_mut() {
        first.extend(elsewhere.difference(&placed).cloned());
        placed.extend(elsewhere);
    }
    for (i, used) in &per_file {
        let ds = &mut set[*i].ds;
        let with = connectivity
            .iter()
            .filter(|(_, c)| c.get_ref(NODE).is_some_and(|n| used.contains(n)));
        for (id, e) in nodes
            .iter()
            .filter(|(id, _)| used.contains(*id))
            .chain(with)
        {
            add(ds, id, e.class());
            ds.entries.get_mut(id).expect("just added").merge_from(e);
        }
    }
    notes.count(
        "Boundary topological nodes put into the TP files that use them",
        placed.len(),
    );
    for (id, e) in nodes.iter().filter(|(id, _)| !placed.contains(*id)) {
        let what = "Boundary topological nodes left out, as nothing uses them";
        notes.count(what, 1);
        notes.lost.extend(kept_object(id, e));
    }
    for file in set {
        let on = dependencies(file);
        if on.iter().any(|d| gone.contains(d)) {
            let left: Vec<String> = on.into_iter().filter(|d| !gone.contains(d)).collect();
            depend_on(file, &left);
        }
    }
}

/// `limitType` to `kind`, and the now required duration and direction. PATL,
/// its threshold PATLT and the voltage limits hold for good, the others for a
/// time.
fn limit_types(file: &mut File, notes: &mut Notes) {
    for id in file.ids(|e| e.type_name() == "OperationalLimitType") {
        let Some(FieldValue::Resource(old)) =
            take(&mut file.ds, &id, "OperationalLimitType.limitType")
        else {
            notes.count("Limit types without a limitType", 1);
            continue;
        };
        let kind = old.rsplit('.').next().unwrap_or(&old).to_string();
        file.value(
            &id,
            "OperationalLimitType.kind",
            &format!("LimitKind.{kind}"),
        );
        let lasting = matches!(
            kind.as_str(),
            "patl" | "patlt" | "highVoltage" | "lowVoltage"
        );
        file.text(&id, "OperationalLimitType.isInfiniteDuration", lasting);
        if !lasting
            && file.ds.entries[&id]
                .get("OperationalLimitType.acceptableDuration")
                .is_none()
        {
            notes.count(
                "Limit types held for a time that the source does not say",
                1,
            );
        }
        const DURATION: &str = "OperationalLimitType.acceptableDuration";
        if lasting && let Some(v) = take(&mut file.ds, &id, DURATION) {
            notes.lose(
                "Durations of permanent limit types left out",
                of_object("OperationalLimitType", &id, vec![(DURATION.to_string(), v)]),
            );
        }
        if file.ds.entries[&id]
            .get("OperationalLimitType.direction")
            .is_none()
        {
            let direction = match kind.as_str() {
                "highVoltage" => "high",
                "lowVoltage" => "low",
                _ => "absoluteValue",
            };
            file.value(
                &id,
                "OperationalLimitType.direction",
                &format!("OperationalLimitDirectionKind.{direction}"),
            );
        }
    }
}

/// `OperationalLimitSet.Terminal`, required in 3.0: that of the set's
/// equipment, where it has only one.
fn limit_sets(file: &mut File, whole: &CimDataset, notes: &mut Notes) {
    const TERMINAL: &str = "OperationalLimitSet.Terminal";
    let open =
        file.ids(|e| e.type_name() == "OperationalLimitSet" && e.get_ref(TERMINAL).is_none());
    if open.is_empty() {
        return;
    }
    let mut terminals: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in whole.entries.values() {
        if let Some(equipment) = e.get_ref("Terminal.ConductingEquipment") {
            terminals.entry(equipment).or_default().push(e.mrid());
        }
    }
    for id in open {
        let found = file.ds.entries[&id]
            .get_ref("OperationalLimitSet.Equipment")
            .and_then(|e| terminals.get(e));
        match found.map(Vec::as_slice) {
            Some([one]) => file.value(&id, TERMINAL, one),
            _ => notes.count(
                "Limit sets at equipment with several terminals, which 3.0 wants at one of them",
                1,
            ),
        }
    }
}

/// A machine's zero- and negative-sequence impedances from per unit on its
/// rating to ohm.
fn machine_impedances(file: &mut File, whole: &CimDataset, notes: &mut Notes) {
    const KEYS: [&str; 4] = [
        "SynchronousMachine.r0",
        "SynchronousMachine.r2",
        "SynchronousMachine.x0",
        "SynchronousMachine.x2",
    ];
    for id in file.ids(|e| e.type_name() == "SynchronousMachine") {
        let machine = &file.ds.entries[&id];
        let given: Vec<(&'static str, f64)> = KEYS
            .iter()
            .filter_map(|k| Some((*k, machine.get_f64(k)?)))
            .filter(|(_, v)| *v != 0.0)
            .collect();
        if given.is_empty() {
            continue;
        }
        let positive = |v: Option<f64>| v.filter(|v| *v > 0.0);
        let rated = positive(machine.get_f64("RotatingMachine.ratedU"));
        let voltage = rated.or_else(|| positive(nominal_voltage(machine, whole)));
        let power = positive(machine.get_f64("RotatingMachine.ratedS"));
        let (Some(u), Some(s)) = (voltage, power) else {
            let mut had = Vec::new();
            for (key, _) in given {
                had.extend(take(&mut file.ds, &id, key).map(|v| (key.to_string(), v)));
            }
            notes.lose(
                "Machines whose r0, x0, r2, x2 are left out, as no rating turns them from per unit to ohm",
                of_object("SynchronousMachine", &id, had),
            );
            continue;
        };
        for (key, v) in given {
            file.text(&id, key, v * u * u / s);
        }
        notes.count(
            "Machines whose r0, x0, r2, x2 are turned from per unit to ohm",
            1,
        );
        if rated.is_none() {
            notes.count(
                "Machines without a rated voltage, for which the nominal one is taken",
                1,
            );
        }
    }
}

fn nominal_voltage(equipment: &Element, whole: &CimDataset) -> Option<f64> {
    let base = equipment
        .get_ref("ConductingEquipment.BaseVoltage")
        .or_else(|| {
            whole
                .entries
                .get(equipment.get_ref("Equipment.EquipmentContainer")?)?
                .get_ref("VoltageLevel.BaseVoltage")
        })?;
    whole
        .entries
        .get(base)?
        .get_f64("BaseVoltage.nominalVoltage")
}

/// A two-winding transformer's impedance at its end 1, where 3.0 wants all of
/// it: end 2's referred by the square of the rated ratio and added.
fn transformer_impedances(file: &mut File, notes: &mut Notes) {
    let mut ends: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
    for e in file.ds.entries.values() {
        if let (Some(transformer), Some(n)) = (
            e.get_ref("PowerTransformerEnd.PowerTransformer"),
            e.get_f64("TransformerEnd.endNumber"),
        ) {
            ends.entry(transformer.to_string())
                .or_default()
                .push((n as i64, e.mrid().to_string()));
        }
    }
    for ends in ends.values_mut() {
        ends.sort_unstable();
        let [(_, first), (_, second)] = ends.as_slice() else {
            continue;
        };
        let get =
            |file: &File, id: &str, key: &str| file.ds.entries[id].get_f64(key).unwrap_or_default();
        let u1 = get(file, first, "PowerTransformerEnd.ratedU");
        let u2 = get(file, second, "PowerTransformerEnd.ratedU");
        if u1 <= 0.0 || u2 <= 0.0 {
            continue;
        }
        let ratio = (u1 / u2) * (u1 / u2);
        let mut moved = false;
        for (key, factor) in [
            ("PowerTransformerEnd.r", ratio),
            ("PowerTransformerEnd.x", ratio),
            ("PowerTransformerEnd.r0", ratio),
            ("PowerTransformerEnd.x0", ratio),
            ("PowerTransformerEnd.g", 1.0 / ratio),
            ("PowerTransformerEnd.b", 1.0 / ratio),
            ("PowerTransformerEnd.g0", 1.0 / ratio),
            ("PowerTransformerEnd.b0", 1.0 / ratio),
        ] {
            let v = get(file, second, key);
            if v != 0.0 {
                let sum = get(file, first, key) + v * factor;
                file.text(first, key, sum);
                file.text(second, key, 0);
                moved = true;
            }
        }
        if moved {
            notes.count(
                "Transformers whose impedance is moved from end 2 to end 1",
                1,
            );
        }
    }
}

/// `DCLineSegment.resistance`, `inductance` and `capacitance` from the
/// per-length parameters 3.0 no longer has.
fn dc_lines(file: &mut File, notes: &mut Notes) {
    for id in file.ids(|e| e.type_name() == "DCLineSegment") {
        let Some(FieldValue::Resource(parameter)) =
            take(&mut file.ds, &id, "DCLineSegment.PerLengthParameter")
        else {
            continue;
        };
        let bare = |id: &str| id.trim_start_matches('#').to_string();
        let parameter = file
            .ds
            .foreign
            .iter()
            .find(|(k, _)| bare(k) == bare(&parameter))
            .map(|(_, e)| e.clone());
        let length = file.ds.entries[&id].get_f64("DCLineSegment.length");
        let (Some(parameter), Some(length)) = (parameter, length) else {
            notes.count(
                "DC lines whose per-length parameters or length are missing",
                1,
            );
            continue;
        };
        for (field, key) in [
            ("resistance", "DCLineSegment.resistance"),
            ("inductance", "DCLineSegment.inductance"),
            ("capacitance", "DCLineSegment.capacitance"),
        ] {
            let per_length = parameter.get_f64(&format!("PerLengthDCLineParameter.{field}"));
            if let Some(v) = per_length
                && file.ds.entries[&id].get(key).is_none()
            {
                file.text(&id, key, v * length);
            }
        }
        notes.count("DC lines given their totals from per-length parameters", 1);
    }
    file.ds
        .foreign
        .retain(|_, e| e.local_name() != "PerLengthDCLineParameter");
}

/// What EQ file `at` states and 3.0 has in SSH, into SSH file `to`: limits'
/// values, voltages of sources, and that equipment is in service, which 2.4.15
/// has no attribute for.
fn into_hypothesis(set: &mut [File], at: usize, to: Option<usize>, notes: &mut Notes) {
    let mut moves: Vec<(String, &'static ClassDef, String, FieldValue)> = Vec::new();
    let file = &mut set[at];
    for class in LIMITS {
        for id in file.ids(|e| e.type_name() == class) {
            let key = format!("{class}.value");
            if let Some(value) = take(&mut file.ds, &id, &key) {
                set_normal(&mut file.ds, &id, class, &value);
                moves.push((id.clone(), file.ds.entries[&id].class(), key, value));
            }
        }
    }
    let mut unplaced = Vec::new();
    for id in file.ids(|e| e.type_name() == "EnergySource") {
        for key in ["EnergySource.voltageAngle", "EnergySource.voltageMagnitude"] {
            if let Some(value) = take(&mut file.ds, &id, key) {
                moves.push((
                    id.clone(),
                    file.ds.entries[&id].class(),
                    key.to_string(),
                    value.clone(),
                ));
                unplaced.push(of_object(
                    "EnergySource",
                    &id,
                    vec![(key.to_string(), value)],
                ));
            }
        }
    }
    for (parent, key, value) in [
        ("Equipment", "Equipment.inService", "true"),
        ("Switch", "Switch.locked", "false"),
    ] {
        for id in file.ids(|e| is_a(e, parent)) {
            moves.push((
                id.clone(),
                file.ds.entries[&id].class(),
                key.to_string(),
                FieldValue::Text(value.into()),
            ));
        }
    }
    let Some(to) = to else {
        notes.count(
            "Equipment files with no SSH file beside them, whose limits are their normal values only",
            1,
        );
        for record in unplaced {
            notes.lose(
                "Voltages of energy sources left out, as 3.0 has them in SSH",
                record,
            );
        }
        return;
    };
    let ds = &mut set[to].ds;
    for (id, class, key, value) in moves {
        add(ds, &id, class);
        if ds.entries[&id].get(&key).is_none() {
            self::set(ds, &id, &key, value);
        }
    }
}

fn set_normal(ds: &mut CimDataset, id: &str, class: &str, value: &FieldValue) {
    if number(value).is_some() {
        set(ds, id, &format!("{class}.normalValue"), value.clone());
    }
}

/// `file` as its 3.0 files, one per profile.
fn write(
    file: &File,
    out: &mut Vec<(String, String)>,
    names: &mut HashSet<String>,
    notes: &mut Notes,
) -> Result<Vec<String>, Cgmes24Error> {
    let error = |e: Box<dyn std::error::Error>| Cgmes24Error(format!("{}: {e}", file.name));
    let profiles = type_registry()
        .schema("cgmes")
        .expect("the CGMES family is registered")
        .profiles;
    let mut codes = file.codes.clone();
    // A header may not say that the file has operation or short-circuit data.
    if file.has("EQ") {
        for code in ["OP", "SC"] {
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
    }
    codes.retain(|c| *c != "DY");

    let mut ds = file.ds.clone();
    let header = file.header().expect("read finds the profile there").clone();
    ds.remove(header.mrid());
    let mut written = CimDataset::new();
    let mut models = Vec::new();
    for (i, code) in codes.iter().enumerate() {
        let uri = profiles
            .iter()
            .find(|(c, _)| c == code)
            .map(|(_, uri)| *uri)
            .expect("a CGMES 3.0 profile");
        let id = if i == 0 {
            header.mrid().to_string()
        } else {
            let name = format!("cgmes24/{}/{code}", header.mrid());
            format!("urn:uuid:{}", uuid_v5(&name))
        };
        let mut own = Element::with_fields(header.class(), id.clone(), header.fields().clone());
        for old in header.fields()["Model.profile"].values() {
            own.remove_value("Model.profile", &old.owned());
        }
        own.add_field("Model.profile", FieldValue::Text(uri.to_string()));
        if i > 0 {
            own.add_field(
                "Model.DependentOn",
                FieldValue::Resource(header.mrid().to_string()),
            );
        }
        ds.entries.insert(id.clone(), own);
        let xml = dataset_to_xml_for_profile(&ds, code).map_err(error)?;
        ds.entries.remove(&id);
        let content = CimDataset::decode_str(&xml).map_err(error)?;
        // The header alone.
        if i > 0 && content.entries.len() <= 1 {
            continue;
        }
        written.merge(content);
        out.push((file_name(&file.name, code, i == 0, names), xml));
        models.push(id);
    }
    lost(&ds, &written, notes);
    Ok(models)
}

/// Counts what `read` holds and `written` does not.
fn lost(read: &CimDataset, written: &CimDataset, notes: &mut Notes) {
    for (id, e) in &read.entries {
        let kept = written.entries.get(id);
        if kept.is_none() {
            notes.count(format!("{} objects left out", e.type_name()), 1);
            notes.lost.extend(kept_object(id, e));
            continue;
        }
        // The mRID is the id itself, and files that only describe an object
        // do not repeat it.
        for key in e.fields().keys().filter(|k| **k != MRID) {
            if kept.is_none_or(|k| k.get(key).is_none()) {
                let value = e.fields()[*key].clone();
                notes.lose(
                    format!("{key} left out, as 3.0 has no place for it"),
                    of_object(e.type_name(), id, vec![(key.to_string(), value)]),
                );
            }
        }
    }
    for e in read.foreign.values() {
        notes.count(
            format!(
                "{} objects left out, as 3.0 has no such class",
                e.local_name()
            ),
            1,
        );
        notes.lost.extend(kept_object(e.mrid(), e));
    }
}

/// The name of `source`'s file for `code`: its own for the first, with `_EQ`
/// turned into the code, or the code added, for another.
fn file_name(source: &str, code: &str, first: bool, names: &mut HashSet<String>) -> String {
    let base = source.rsplit(['/', '\\']).next().unwrap_or(source);
    let stem = base.rsplit_once('.').map_or(base, |(stem, _)| stem);
    let stem = if first {
        stem.to_string()
    } else {
        match stem.rfind("_EQ") {
            Some(at) if !stem[at + 3..].starts_with(|c: char| c.is_alphanumeric()) => {
                format!("{}_{code}{}", &stem[..at], &stem[at + 3..])
            }
            _ => format!("{stem}_{code}"),
        }
    };
    let mut name = format!("{stem}.xml");
    let mut n = 2;
    while !names.insert(name.clone()) {
        name = format!("{stem}_{n}.xml");
        n += 1;
    }
    name
}
