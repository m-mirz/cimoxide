//! An IIDM network as a CGMES model: EQ, SSH and TP, and SV where the file has
//! voltages.
//!
//! IIDM is near CGMES, and most of it maps one to one:
//!
//! - **Nodes** of a node/breaker voltage level and **buses** of a bus/breaker one
//!   are `ConnectivityNode`s; what an `internalConnection` joins is one of them.
//!   The topological nodes are what closed switches join, but for those that are
//!   `retained`. A bus is a `BusbarSection` too, as in the other converters.
//! - **Equipment** that is not connected is at the node it can be connected to,
//!   its terminal not `connected`. [`Options::breakers`] adds none: the file says
//!   by itself what is switched off.
//! - **Networks in a network** make one model.
//!
//! [`super::branches`] has lines and transformers, [`super::injections`] what is
//! at one node, [`super::dc`] direct current, [`super::extensions`] what
//! extensions add.
//!
//! **mRIDs.** An id that is a UUID is the mRID, and so are the UUIDs that PowSyBl
//! keeps, of a network read from CGMES, for what IIDM has no element for:
//! terminals, windings, tap changers, controls, units and limits. A model that
//! went through PowSyBl still has its ids then. Any other id makes a key.
//!
//! What a file has and the model does not is noted and kept as source data.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::extensions::MachineAt;
use super::parse::{Element, File, IidmError, value_of};
use crate::build::{Builder, Finished, Header, NO_STATE, PROFILES, is_uuid};
use crate::grid::{SvState, UnionFind, kv_text, positive, terminal};
use crate::source::{Fields, Value};
use crate::{Model, Options, SourceData, SourceRecord};

/// The base of the least impedance a branch gets, per unit of 100 MVA: no solver
/// takes none.
const LEAST_X: f64 = 1e-5;

/// A voltage level, and where it is.
pub(super) struct Level<'a> {
    pub element: &'a Element,
    pub kv: f64,
    /// Its substation, by place in [`Map::stations`].
    station: usize,
    pub vl: String,
    pub bv: String,
    pub substation: String,
    pub region: String,
}

/// A substation, or the place of a voltage level that is in none.
struct Station<'a> {
    element: Option<&'a Element>,
    key: String,
    name: String,
}

/// A node of a node/breaker voltage level or a bus of a bus/breaker one.
pub(super) struct Point {
    pub level: usize,
    pub key: String,
    pub name: String,
}

/// Where a side of an element is.
#[derive(Clone, Copy, Debug)]
pub(super) struct End {
    pub point: usize,
    pub on: bool,
}

/// An element with sides.
pub(super) struct Item<'a> {
    pub element: &'a Element,
    pub key: String,
    /// The voltage level it is in, if in one.
    level: Option<usize>,
    pub ends: Vec<Option<End>>,
}

struct Switch<'a> {
    element: &'a Element,
    points: [usize; 2],
    level: usize,
}

/// What a machine, a compensator or a tap changer is to hold.
pub(super) struct Hold {
    /// The equipment or tap changer, and its element's key, name and id.
    pub equipment: String,
    pub tap: bool,
    pub key: String,
    pub name: String,
    pub id: String,
    /// `voltage`, `reactivePower` or `activePower`.
    pub mode: &'static str,
    pub on: bool,
    pub target: f64,
    pub deadband: Option<f64>,
    /// Whether it moves in steps.
    pub discrete: bool,
    /// Whose terminal it looks at, and the side.
    pub at: (String, usize),
    /// The control's mRID, where the file has one.
    pub called: Option<String>,
}

pub(super) struct Map<'a> {
    pub b: Builder,
    pub sv: SvState,
    stations: Vec<Station<'a>>,
    pub levels: Vec<Level<'a>>,
    level_of: HashMap<&'a str, usize>,
    pub points: Vec<Point>,
    node_of: HashMap<(usize, i64), usize>,
    bus_of: HashMap<&'a str, usize>,
    switches: Vec<Switch<'a>>,
    /// Nodes that are one, by an internal connection.
    joined: Vec<[usize; 2]>,
    /// The first node of the topological node each is in.
    pub root: Vec<usize>,
    /// Each node's `ConnectivityNode` and `TopologicalNode`.
    pub nodes: Vec<[String; 2]>,
    /// By the element's name in its newer form.
    pub items: HashMap<&'a str, Vec<Item<'a>>>,
    /// What has no sides: tie lines, areas and what is not read.
    pub others: HashMap<&'a str, Vec<&'a Element>>,
    /// The CIM terminals, by an element's id and its side from 1, and the node.
    pub terminals: HashMap<(String, usize), (String, usize)>,
    /// What an element became, by its id.
    pub ids: HashMap<String, String>,
    base_voltages: BTreeMap<String, String>,
    /// kV and degrees at a topological node.
    pub volts: BTreeMap<usize, (f64, f64)>,
    /// The load groups by class, and their area as `""`.
    pub load_groups: HashMap<String, String>,
    /// The topological nodes joined by a branch in service.
    pub joins: Vec<(usize, usize)>,
    pub holds: Vec<Hold>,
    pub limit_types: HashMap<String, String>,
    /// The mRIDs that something has, in lower case.
    claimed: HashSet<String>,
    /// Aliases and properties that were used, by element id and name.
    used: HashSet<(String, String)>,
    notes: Vec<(String, usize)>,
    pub records: Vec<SourceRecord>,
    /// The extensions, by the id of what they are of and their name.
    pub extensions: HashMap<(&'a str, &'a str), &'a Element>,
    /// Those that were read.
    pub read: HashSet<(String, String)>,
    pub machines: Vec<MachineAt>,
    /// The topological nodes that take the imbalance.
    pub slack: Vec<usize>,
    /// Those whose angles the load flow took as the reference.
    pub references: Vec<usize>,
    /// Whether any machine has a share of the imbalance by the file.
    pub shared: bool,
    /// Whether there are data for the SC and for the GL.
    pub short_circuit: bool,
    pub placed: bool,
}

/// How many sides each element with any has.
fn sides(name: &str) -> usize {
    match name {
        "line"
        | "twoWindingsTransformer"
        | "voltageSourceConverter"
        | "lineCommutatedConverter" => 2,
        "threeWindingsTransformer" => 3,
        "generator"
        | "battery"
        | "load"
        | "shuntCompensator"
        | "staticVarCompensator"
        | "boundaryLine"
        | "busbarSection"
        | "vscConverterStation"
        | "lccConverterStation"
        | "ground" => 1,
        _ => 0,
    }
}

/// What an element that is not converted is about.
fn kind_of(name: &str) -> &'static str {
    match name {
        name if name.starts_with("dc") => "elements of DC grids without a node",
        "ground" => "groundings",
        "overloadManagementSystem" => "overload management systems",
        "area" => "areas of another type than ControlArea",
        "voltageAngleLimit" => "limits of voltage angles",
        _ => "elements that are not known",
    }
}

/// The key of an element's id. A colon in it is doubled, so that none is the
/// key of something made for another element.
pub(super) fn key_of(id: &str) -> String {
    match uuid_of(id) {
        Some(uuid) => uuid.to_string(),
        None => format!("id:{}", id.replace(':', "::")),
    }
}

/// The UUID an id is, with or without the underscore of an `rdf:ID`.
fn uuid_of(id: &str) -> Option<&str> {
    let id = id.strip_prefix('_').unwrap_or(id);
    is_uuid(id).then_some(id)
}

pub(super) fn name_of(element: &Element) -> &str {
    let name = element.get("name").map(str::trim);
    name.filter(|n| !n.is_empty())
        .unwrap_or_else(|| element.id())
}

/// The value of `element`'s alias of the type or property of the name `name`.
pub(super) fn named<'a>(element: &'a Element, name: &str) -> Option<&'a str> {
    let alias = element.all("alias").find(|a| a.get("type") == Some(name));
    let alias = alias.map(|a| a.text.as_str());
    let of = |p: &&Element| p.get("name") == Some(name);
    alias.or_else(|| element.all("property").find(of)?.get("value"))
}

impl<'a> Map<'a> {
    fn new(stem: &str) -> Self {
        Self {
            b: Builder::new(stem),
            sv: SvState::default(),
            stations: Vec::new(),
            levels: Vec::new(),
            level_of: HashMap::new(),
            points: Vec::new(),
            node_of: HashMap::new(),
            bus_of: HashMap::new(),
            switches: Vec::new(),
            joined: Vec::new(),
            root: Vec::new(),
            nodes: Vec::new(),
            items: HashMap::new(),
            others: HashMap::new(),
            terminals: HashMap::new(),
            ids: HashMap::new(),
            base_voltages: BTreeMap::new(),
            volts: BTreeMap::new(),
            load_groups: HashMap::new(),
            joins: Vec::new(),
            holds: Vec::new(),
            limit_types: HashMap::new(),
            claimed: HashSet::new(),
            used: HashSet::new(),
            notes: Vec::new(),
            records: Vec::new(),
            extensions: HashMap::new(),
            read: HashSet::new(),
            machines: Vec::new(),
            slack: Vec::new(),
            references: Vec::new(),
            shared: false,
            short_circuit: false,
            placed: false,
        }
    }

    // --- Notes ---

    /// Counts `text`, a note that begins with how many it is of.
    pub fn note(&mut self, text: &str) {
        self.note_of(1, text);
    }

    pub fn note_of(&mut self, count: usize, text: &str) {
        if count == 0 {
            return;
        }
        match self.notes.iter_mut().find(|(t, _)| t == text) {
            Some((_, n)) => *n += count,
            None => self.notes.push((text.to_string(), count)),
        }
    }

    /// As [`note`](Self::note), of `fields` of `element` that were left out.
    pub fn lose(&mut self, element: &Element, fields: Fields, text: &str) {
        self.note(text);
        self.keep(&element.name, element.id(), fields);
    }

    /// The `attributes` of `element`, as [`lose`](Self::lose) takes them.
    pub fn some(element: &Element, attributes: &[&str]) -> Fields {
        let of = |name: &&str| Some((name.to_string(), value_of(element.get(name)?)));
        attributes.iter().filter_map(of).collect()
    }

    /// Keeps `fields` as source data of the element `id`.
    fn keep(&mut self, table: &str, id: &str, fields: Fields) {
        // The objects are known once all are written.
        self.records.push(SourceRecord::new(table, id, fields));
    }

    // --- Ids ---

    /// Gives what `key` will name the mRID that `element` has as `name`, if it is
    /// a UUID that nothing else has.
    pub fn call(&mut self, element: &Element, name: &str, key: &str) {
        let Some(uuid) = named(element, name).and_then(uuid_of) else {
            return;
        };
        self.call_as(uuid, key);
        self.used.insert((element.id().into(), name.into()));
    }

    pub fn call_as(&mut self, uuid: &str, key: &str) {
        if let Some(uuid) = uuid_of(uuid)
            && self.claimed.insert(uuid.to_lowercase())
        {
            self.b.call(key, uuid);
        }
    }

    /// Marks what `element` has as `name` as used.
    pub fn uses(&mut self, element: &Element, name: &str) {
        self.used.insert((element.id().into(), name.into()));
    }

    // --- Reading ---

    /// Sorts the elements of `network` by what they are.
    fn gather(&mut self, network: &'a Element) -> Result<(), IidmError> {
        for e in &network.children {
            match e.name.as_str() {
                "network" => {
                    self.note("network(s) in the network made one model with it");
                    self.gather(e)?;
                }
                "substation" => {
                    let station = self.stations.len();
                    let key = self.element_key(e)?;
                    self.stations.push(Station {
                        element: Some(e),
                        key,
                        name: name_of(e).to_string(),
                    });
                    for e in &e.children {
                        match e.name.as_str() {
                            "voltageLevel" => self.level(e, station)?,
                            _ => self.sort(e, None)?,
                        }
                    }
                }
                "voltageLevel" => {
                    let station = self.stations.len();
                    self.stations.push(Station {
                        element: None,
                        key: format!("{}:substation", key_of(e.id())),
                        name: name_of(e).to_string(),
                    });
                    self.level(e, station)?;
                    self.note(
                        "voltage level(s) in no substation given one of their own, as CGMES has \
                         them in one",
                    );
                }
                _ => self.sort(e, None)?,
            }
        }
        Ok(())
    }

    /// The key of `element`, whose id nothing else may have.
    fn element_key(&mut self, element: &Element) -> Result<String, IidmError> {
        let id = element.id();
        let claim = uuid_of(id).map_or_else(|| format!("id:{id}"), str::to_lowercase);
        if id.is_empty() || !self.claimed.insert(claim) {
            return Err(IidmError::Unsupported(match id {
                "" => format!("a {} has no id", element.name),
                _ => format!("two elements have the id {id}"),
            }));
        }
        Ok(key_of(id))
    }

    fn sort(&mut self, e: &'a Element, level: Option<usize>) -> Result<(), IidmError> {
        let name = e.name.as_str();
        if ["alias", "property"].contains(&name) {
            return Ok(());
        }
        if sides(name) == 0 {
            if !["extension", "voltageAngleLimit"].contains(&name) {
                self.element_key(e)?;
            }
            self.others.entry(name).or_default().push(e);
            return Ok(());
        }
        let key = self.element_key(e)?;
        self.items.entry(name).or_default().push(Item {
            element: e,
            key,
            level,
            ends: Vec::new(),
        });
        Ok(())
    }

    fn level(&mut self, e: &'a Element, station: usize) -> Result<(), IidmError> {
        self.element_key(e)?;
        let level = self.levels.len();
        let mut kv = e.or("nominalV", 0.0);
        if !positive(kv) {
            self.note("voltage level(s) without a nominal voltage: taken as 1 kV");
            kv = 1.0;
        }
        self.level_of.insert(e.id(), level);
        self.levels.push(Level {
            element: e,
            kv,
            station,
            vl: String::new(),
            bv: String::new(),
            substation: String::new(),
            region: String::new(),
        });
        for e in &e.children {
            match e.name.as_str() {
                "busBreakerTopology" => {
                    for bus in e.all("bus") {
                        let key = self.element_key(bus)?;
                        self.bus_of.insert(bus.id(), self.points.len());
                        self.points.push(Point {
                            level,
                            key,
                            name: name_of(bus).to_string(),
                        });
                        self.others.entry("bus").or_default().push(bus);
                    }
                    self.switches(e, level)?;
                }
                "nodeBreakerTopology" => {
                    for bar in e.all("busbarSection") {
                        self.sort(bar, Some(level))?;
                    }
                    self.switches(e, level)?;
                    for node in e.all("inj").filter_map(|i| i.int("node")) {
                        self.node(level, node);
                    }
                    for c in e.all("internalConnection") {
                        if let [Some(a), Some(b)] = ["node1", "node2"].map(|n| c.int(n)) {
                            let pair = [a, b].map(|n| self.node(level, n));
                            self.joined.push(pair);
                        }
                    }
                }
                _ => self.sort(e, Some(level))?,
            }
        }
        Ok(())
    }

    fn switches(&mut self, topology: &'a Element, level: usize) -> Result<(), IidmError> {
        for e in topology.all("switch") {
            self.element_key(e)?;
            let ends = ["1", "2"].map(|side| self.end(e, side, Some(level)));
            let [Some(a), Some(b)] = ends else {
                self.lose(
                    e,
                    e.row(),
                    "switch(es) without a node at each side left out",
                );
                continue;
            };
            self.switches.push(Switch {
                element: e,
                points: [a.point, b.point],
                level,
            });
        }
        Ok(())
    }

    /// Node `number` of a voltage level.
    fn node(&mut self, level: usize, number: i64) -> usize {
        let points = &mut self.points;
        let id = self.levels[level].element.id();
        *self.node_of.entry((level, number)).or_insert_with(|| {
            points.push(Point {
                level,
                key: format!("{}:node:{number}", key_of(id)),
                name: format!("{id} {number}"),
            });
            points.len() - 1
        })
    }

    /// Where the side `side` (`""`, `"1"`) of `e` is, in `level`.
    fn end(&mut self, e: &Element, side: &str, level: Option<usize>) -> Option<End> {
        if let (Some(node), Some(level)) = (e.int(&format!("node{side}")), level) {
            let point = self.node(level, node);
            return Some(End { point, on: true });
        }
        let bus = |name: &str| self.bus_of.get(e.get(&format!("{name}{side}"))?).copied();
        let at = |point, on| Some(End { point, on });
        match bus("bus") {
            Some(point) => at(point, true),
            None => at(bus("connectableBus")?, false),
        }
    }

    /// Finds the sides of all elements.
    fn sides(&mut self) {
        let mut items = std::mem::take(&mut self.items);
        for (name, items) in &mut items {
            let n = sides(name);
            for item in items.iter_mut() {
                let sides = (1..=n).map(|k| {
                    let side = if n == 1 { String::new() } else { k.to_string() };
                    let level = item.element.get(&format!("voltageLevelId{side}"));
                    let level = level.and_then(|id| self.level_of.get(id)).copied();
                    self.end(item.element, &side, level.or(item.level))
                });
                item.ends = sides.collect();
            }
        }
        self.items = items;
    }

    /// The elements called `name`, taken out.
    pub fn take(&mut self, name: &str) -> Vec<Item<'a>> {
        self.items.remove(name).unwrap_or_default()
    }

    /// The sides of `item`, all of them; notes one of `what` that has not each.
    pub fn ends<const N: usize>(&mut self, item: &Item, what: &str) -> Option<[End; N]> {
        let ends: Option<Vec<End>> = item.ends.iter().copied().collect();
        let ends = ends.and_then(|ends| ends.try_into().ok());
        if ends.is_none() {
            let text = format!("{what} without a node at every side left out");
            self.lose(item.element, item.element.row(), &text);
        }
        ends
    }

    // --- Containers and nodes ---

    /// The `BaseVoltage` of `kv`.
    pub fn base_voltage(&mut self, kv: f64) -> String {
        let text = kv_text(kv);
        if let Some(id) = self.base_voltages.get(&text) {
            return id.clone();
        }
        let b = &mut self.b;
        let id = b.add("BaseVoltage", &format!("bv:{text}"), &format!("{text} kV"));
        b.num(&id, "BaseVoltage.nominalVoltage", kv);
        self.base_voltages.insert(text, id.clone());
        id
    }

    /// A region of `class`, which the substation `e` names by the property `of`
    /// or else is called `name`.
    fn region(
        &mut self,
        known: &mut HashMap<String, String>,
        class: &str,
        (e, of): (Option<&Element>, &str),
        name: &str,
    ) -> (String, bool) {
        let uuid = e.and_then(|e| uuid_of(named(e, of)?));
        let key = match uuid {
            Some(uuid) => format!("{class}:{uuid}"),
            None => format!("{class}:{name}"),
        };
        if let (Some(e), Some(_)) = (e, uuid) {
            self.uses(e, of);
        }
        if let Some(id) = known.get(&key) {
            return (id.clone(), false);
        }
        if let Some(uuid) = uuid {
            self.call_as(uuid, &key);
        }
        let id = self.b.add(class, &key, name);
        known.insert(key, id.clone());
        (id, true)
    }

    /// Regions, substations and voltage levels.
    fn containers(&mut self, stem: &str) {
        let mut known = HashMap::new();
        let mut placed: Vec<Option<[String; 2]>> = vec![None; self.stations.len()];
        for l in 0..self.levels.len() {
            let at = self.levels[l].station;
            if placed[at].is_none() {
                placed[at] = Some(self.station(at, stem, &mut known));
            }
            let [substation, region] = placed[at].clone().expect("a station that was placed");
            let (e, kv) = (self.levels[l].element, self.levels[l].kv);
            let bv = self.base_voltage(kv);
            let b = &mut self.b;
            let vl = b.add("VoltageLevel", &key_of(e.id()), name_of(e));
            describe(b, &vl, e);
            b.link(&vl, "VoltageLevel.Substation", &substation);
            b.link(&vl, "VoltageLevel.BaseVoltage", &bv);
            for side in ["high", "low"] {
                let limit = format!("{side}VoltageLimit");
                if let Some(limit_kv) = e.num(&limit).filter(|v| positive(*v)) {
                    b.num(&vl, &format!("VoltageLevel.{limit}"), limit_kv);
                }
            }
            self.ids.insert(e.id().into(), vl.clone());
            let level = &mut self.levels[l];
            (level.vl, level.bv) = (vl, bv);
            (level.substation, level.region) = (substation, region);
        }
        // One without a voltage level is in the file all the same.
        for (at, placed) in placed.iter().enumerate() {
            if placed.is_none() {
                self.station(at, stem, &mut known);
            }
        }
    }

    /// Writes a substation, and gives it with its region.
    fn station(
        &mut self,
        at: usize,
        stem: &str,
        known: &mut HashMap<String, String>,
    ) -> [String; 2] {
        let Station { element, key, name } = &self.stations[at];
        let (element, key, name) = (*element, key.clone(), name.clone());
        let country = element.and_then(|e| e.get("country").or(named(e, "CGMES.regionName")));
        let of = (element, "CGMES.regionId");
        let whole = country.unwrap_or(stem).to_string();
        let (region, _) = self.region(known, "GeographicalRegion", of, &whole);
        let part = element.and_then(|e| e.get("tso").or(e.get("geographicalTags")));
        let part = part.unwrap_or(&whole);
        let of = (element, "CGMES.subRegionId");
        // Told by its name, that is of one region: names of parts repeat.
        let known_as = if of.0.and_then(|e| uuid_of(named(e, of.1)?)).is_some() {
            part.to_string()
        } else {
            match part == whole {
                true => whole.clone(),
                false => format!("{whole} {part}"),
            }
        };
        let (area, new) = self.region(known, "SubGeographicalRegion", of, &known_as);
        if new {
            self.b.link(&area, "SubGeographicalRegion.Region", &region);
        }
        let id = self.b.add("Substation", &key, &name);
        self.b.link(&id, "Substation.Region", &area);
        if let Some(e) = element {
            describe(&mut self.b, &id, e);
            self.uses(e, "CGMES.regionName");
            self.ids.insert(e.id().into(), id.clone());
        }
        [id, area]
    }

    /// The nodes, the buses as busbars, and the switches.
    fn nodes(&mut self) {
        let n = self.points.len();
        let mut one = UnionFind::new(n);
        for [a, b] in &self.joined {
            one.union(*a, *b);
        }
        let node: Vec<usize> = (0..n).map(|p| one.find(p)).collect();
        for s in &self.switches {
            if !s.element.is("open") && !s.element.is("retained") {
                one.union(s.points[0], s.points[1]);
            }
        }
        self.root = (0..n).map(|p| one.find(p)).collect();

        // A busbar names the nodes it is at.
        let mut names: HashMap<usize, String> = HashMap::new();
        for bar in self.items.get("busbarSection").into_iter().flatten() {
            if let [Some(end)] = bar.ends[..] {
                let name = name_of(bar.element);
                for p in [node[end.point], self.root[end.point]] {
                    names.entry(p).or_insert_with(|| name.to_string());
                }
            }
        }
        self.nodes = vec![Default::default(); n];
        for p in 0..n {
            let (first, root) = (node[p], self.root[p]);
            if first != p {
                self.nodes[p] = self.nodes[first].clone();
                continue;
            }
            // The root is the first of its nodes.
            let level = &self.levels[self.points[p].level];
            let b = &mut self.b;
            let tn = if root == p {
                let of = &self.points[p];
                // A bus of a file made from CGMES has its topological node's id.
                let key = match is_uuid(&of.key) {
                    true => of.key.clone(),
                    false => format!("{}:tnode", of.key),
                };
                let id = b.add("TopologicalNode", &key, names.get(&p).unwrap_or(&of.name));
                b.link(&id, "TopologicalNode.BaseVoltage", &level.bv);
                b.link(&id, "TopologicalNode.ConnectivityNodeContainer", &level.vl);
                id
            } else {
                self.nodes[root][1].clone()
            };
            let of = &self.points[p];
            let name = names.get(&p).unwrap_or(&of.name);
            let cn = b.add("ConnectivityNode", &format!("{}:cn", of.key), name);
            b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", &level.vl);
            b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);
            self.nodes[p] = [cn, tn];
        }
        self.busbars();
        self.write_switches();
        self.voltages();
    }

    fn busbars(&mut self) {
        for bus in self.others.get("bus").cloned().unwrap_or_default() {
            let point = self.bus_of[bus.id()];
            let end = End { point, on: true };
            let key = format!("{}:busbar", key_of(bus.id()));
            let id = self.equipment("BusbarSection", &key, bus, end);
            self.b.flag(&id, "Equipment.inService", true);
            self.connect((&id, &key), (bus.id(), 1), end);
            self.ids
                .insert(bus.id().into(), self.nodes[point][0].clone());
        }
        for bar in self.take("busbarSection") {
            let Some([end]) = self.ends(&bar, "busbar section(s)") else {
                continue;
            };
            let id = self.equipment("BusbarSection", &bar.key, bar.element, end);
            self.b.flag(&id, "Equipment.inService", true);
            self.call(bar.element, "CGMES.Terminal1", &format!("{}:t1", bar.key));
            self.connect((&id, &bar.key), (bar.element.id(), 1), end);
        }
    }

    fn write_switches(&mut self) {
        for Switch {
            element: e,
            points,
            level,
        } in std::mem::take(&mut self.switches)
        {
            let class = match named(e, "CGMES.originalClass") {
                Some(
                    class @ ("Breaker"
                    | "Disconnector"
                    | "LoadBreakSwitch"
                    | "GroundDisconnector"
                    | "DisconnectingCircuitBreaker"
                    | "Fuse"
                    | "Jumper"
                    | "Cut"),
                ) => class,
                _ => match e.get("kind") {
                    Some("DISCONNECTOR") => "Disconnector",
                    Some("LOAD_BREAK_SWITCH") => "LoadBreakSwitch",
                    _ => "Breaker",
                },
            };
            let key = key_of(e.id());
            let open = e.is("open");
            let normal = named(e, "CGMES.normalOpen").map_or(open, |v| v == "true");
            for name in ["CGMES.originalClass", "CGMES.normalOpen"] {
                self.uses(e, name);
            }
            let vl = self.levels[level].vl.clone();
            let b = &mut self.b;
            let id = b.add(class, &key, name_of(e));
            describe(b, &id, e);
            b.link(&id, "Equipment.EquipmentContainer", &vl);
            b.flag(&id, "Equipment.inService", true);
            b.flag(&id, "Switch.normalOpen", normal);
            b.flag(&id, "Switch.open", open);
            b.flag(&id, "Switch.locked", false);
            b.flag(&id, "Switch.retained", e.is("retained"));
            self.sv.switches.push((id.clone(), open));
            self.ids.insert(e.id().into(), id.clone());
            for (k, point) in points.into_iter().enumerate() {
                self.call(
                    e,
                    &format!("CGMES.Terminal{}", k + 1),
                    &format!("{key}:t{}", k + 1),
                );
                self.connect((&id, &key), (e.id(), k + 1), End { point, on: true });
            }
            if !open && e.is("retained") {
                self.joins
                    .push((self.root[points[0]], self.root[points[1]]));
            }
        }
    }

    /// What may have fictitious injections, and the node it is of.
    pub fn injected(&self) -> Vec<(usize, &'a Element)> {
        let mut found = Vec::new();
        for (l, level) in self.levels.iter().enumerate() {
            for topology in &level.element.children {
                match topology.name.as_str() {
                    "busBreakerTopology" => found.extend(
                        (topology.all("bus")).filter_map(|e| Some((*self.bus_of.get(e.id())?, e))),
                    ),
                    "nodeBreakerTopology" => found.extend(topology.all("inj").filter_map(|e| {
                        let node = (l, e.int("node")?);
                        Some((*self.node_of.get(&node)?, e))
                    })),
                    _ => {}
                }
            }
        }
        found
    }

    /// The voltages the file has: of a bus, of a list of nodes, or of a busbar.
    fn voltages(&mut self) {
        for bus in self.others.remove("bus").unwrap_or_default() {
            let root = self.root[self.bus_of[bus.id()]];
            self.volt(root, bus);
        }
        for l in 0..self.levels.len() {
            let Some(topology) = self.levels[l].element.child("nodeBreakerTopology") else {
                continue;
            };
            for bus in topology.all("bus") {
                let nodes = bus.get("nodes").unwrap_or_default().split(',');
                for node in nodes.filter_map(|n| n.trim().parse().ok()) {
                    if let Some(&point) = self.node_of.get(&(l, node)) {
                        self.volt(self.root[point], bus);
                    }
                }
            }
            for bar in topology.all("busbarSection") {
                let point = bar.int("node").and_then(|n| self.node_of.get(&(l, n)));
                if let Some(&point) = point {
                    self.volt(self.root[point], bar);
                }
            }
        }
    }

    fn volt(&mut self, root: usize, of: &Element) {
        if let [Some(v), Some(angle)] = [of.num("v"), of.num("angle")]
            && positive(v)
        {
            self.volts.entry(root).or_insert((v, angle));
        }
    }

    // --- What the equipment shares ---

    pub fn level_at(&self, end: End) -> &Level<'a> {
        &self.levels[self.points[end.point].level]
    }

    /// The substation at `end`, if the file has one there.
    pub fn station_of(&self, end: End) -> Option<&'a Element> {
        self.stations[self.level_at(end).station].element
    }

    /// The equipment that `element` becomes, of `class`, in the voltage level at
    /// `end`.
    pub fn equipment(&mut self, class: &str, key: &str, element: &Element, end: End) -> String {
        let vl = self.level_at(end).vl.clone();
        let id = self.b.add(class, key, name_of(element));
        describe(&mut self.b, &id, element);
        self.b.link(&id, "Equipment.EquipmentContainer", &vl);
        self.ids.insert(element.id().into(), id.clone());
        id
    }

    /// Marks `id` as in service or not, now and in the state.
    pub fn service(&mut self, id: &str, on: bool) {
        self.b.flag(id, "Equipment.inService", on);
        self.sv.status.push((id.to_string(), on));
    }

    /// The terminal of equipment `id`, keyed `key`, for side `side` of the
    /// element `of`.
    pub fn connect(&mut self, eq: (&str, &str), (of, side): (&str, usize), end: End) -> String {
        self.connect_as(eq, (of, side), side, end)
    }

    /// As [`connect`](Self::connect), the terminal being number `seq`.
    pub fn connect_as(
        &mut self,
        (id, key): (&str, &str),
        (of, side): (&str, usize),
        seq: usize,
        end: End,
    ) -> String {
        let [cn, tn] = &self.nodes[end.point];
        let t = terminal(&mut self.b, id, key, seq, cn, tn, end.on);
        self.terminals
            .insert((of.to_string(), side), (t.clone(), end.point));
        t
    }

    /// The least reactance a branch at `kv` gets.
    pub fn least_x(kv: f64) -> f64 {
        LEAST_X * kv * kv / 100.0
    }

    /// Notes what `element` says that has no place in CGMES and is of any kind.
    pub fn general(&mut self, element: &Element) {
        if element.is("fictitious") {
            self.lose(
                element,
                Self::some(element, &["fictitious"]),
                "element(s) marked as fictitious, which CGMES has no mark for",
            );
        }
    }

    // --- The state ---

    fn state(&mut self) {
        let roots = (0..self.points.len()).filter(|&p| self.root[p] == p);
        let without = roots.filter(|p| !self.volts.contains_key(p)).count();
        self.note_of(
            without,
            "node(s) without a voltage in the file left out of the SV",
        );
        let mut sets = UnionFind::new(self.points.len());
        for &(a, b) in &self.joins {
            sets.union(self.root[a], self.root[b]);
        }
        let mut islands: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &r in self.volts.keys() {
            islands.entry(sets.find(r)).or_default().push(r);
        }
        for (first, members) in islands {
            let of = &self.points[first];
            let (key, name) = (format!("island:{}", of.key), format!("Island {}", of.name));
            let id = self.b.add("TopologicalIsland", &key, &name);
            for r in &members {
                let tn = &self.nodes[*r][1];
                self.b.link(&id, "TopologicalIsland.TopologicalNodes", tn);
            }
            // Without the file saying it, the load flow's choice has the angle 0.
            let zero = |r: &&usize| self.volts[r].1.abs() < 1e-9;
            let slack = |r: &&usize| self.slack.contains(r);
            let first = members.iter().find(|r| self.references.contains(r));
            let first = first.or_else(|| members.iter().filter(zero).find(slack));
            let first = first.or_else(|| members.iter().find(zero));
            if let Some(r) = first.or_else(|| members.iter().find(slack)) {
                let tn = &self.nodes[*r][1];
                self.b
                    .link(&id, "TopologicalIsland.AngleRefTopologicalNode", tn);
            }
        }
        for (r, (v, angle)) in &self.volts {
            self.sv
                .voltage
                .push((self.nodes[*r][1].clone(), *v, *angle));
        }
    }

    /// Notes what was not read, by its kind.
    fn unread(&mut self) {
        let mut left: Vec<&Element> = Vec::new();
        for (_, items) in std::mem::take(&mut self.items) {
            left.extend(items.iter().map(|i| i.element));
        }
        let mut extensions = Vec::new();
        for (name, elements) in std::mem::take(&mut self.others) {
            match name {
                "extension" => extensions = elements,
                _ => left.extend(elements),
            }
        }
        let mut counts: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
        left.sort_by_key(|e| (e.name.as_str(), e.id()));
        for e in left {
            let of = counts.entry(kind_of(&e.name)).or_default();
            *of.entry(&e.name).or_default() += 1;
            self.keep(&e.name, e.id(), e.row());
        }
        for (kind, names) in counts {
            let text = format!("{kind} not converted: {}", list(&names));
            self.note_of(names.values().sum(), &text);
        }
        let mut names: BTreeMap<&str, usize> = BTreeMap::new();
        for e in extensions {
            for x in &e.children {
                let of = (e.id().to_string(), x.name.clone());
                if self.read.contains(&of) {
                    continue;
                }
                *names.entry(&x.name).or_default() += 1;
                self.keep(&x.name, e.id(), x.row());
            }
        }
        if !names.is_empty() {
            let text = format!("extension(s) not converted: {}", list(&names));
            self.note_of(names.values().sum(), &text);
        }
    }

    /// Keeps the aliases and properties of `element` and all in it that were not
    /// used.
    fn names(&mut self, element: &Element) -> [usize; 2] {
        let mut counts = [0; 2];
        for (k, (kind, name)) in [("alias", "type"), ("property", "name")]
            .into_iter()
            .enumerate()
        {
            let mut fields = Fields::new();
            for e in element.all(kind) {
                let name = e.get(name).unwrap_or(kind);
                let of = (element.id().to_string(), name.to_string());
                let value = if k == 0 {
                    &e.text
                } else {
                    e.get("value").unwrap_or_default()
                };
                if !self.used.contains(&of) {
                    fields.push((name.to_string(), Value::Text(value.to_string())));
                }
            }
            counts[k] += fields.len();
            if !fields.is_empty() {
                self.keep(kind, element.id(), fields);
            }
        }
        for child in element
            .children
            .iter()
            .filter(|c| c.get("id").is_some() || !c.children.is_empty())
        {
            // Of these the row is kept whole.
            if child.name == "extension" {
                continue;
            }
            let more = self.names(child);
            counts = [counts[0] + more[0], counts[1] + more[1]];
        }
        counts
    }
}

/// `2 slackTerminal, 1 position`.
fn list(names: &BTreeMap<&str, usize>) -> String {
    let each = names.iter().map(|(name, n)| format!("{n} {name}"));
    each.collect::<Vec<_>>().join(", ")
}

/// The file's id of `element` as the description of `id`.
pub(super) fn describe(b: &mut Builder, id: &str, element: &Element) {
    if uuid_of(element.id()).is_none() {
        let text = format!("IIDM {} {}", element.name, element.id());
        b.text(id, "IdentifiedObject.description", &text);
    }
}

pub fn convert(file: &File, stem: &str, options: &Options) -> Result<Model, IidmError> {
    let mut map = Map::new(stem);
    map.gather(&file.network)?;
    if map.levels.is_empty() {
        return Err(IidmError::Unsupported(
            "the network has no voltage level, so no grid".into(),
        ));
    }
    for e in map.others.get("extension").into_iter().flatten() {
        for x in &e.children {
            map.extensions.entry((e.id(), &x.name)).or_insert(x);
        }
    }
    map.sides();
    map.containers(stem);
    map.nodes();
    map.branches();
    map.injections();
    map.direct_current();
    map.controls();
    map.extend();

    let mut codes = NO_STATE.to_vec();
    if map.volts.is_empty() {
        map.notes.push((
            "the file has no voltages of a load flow: no SV is written".into(),
            0,
        ));
    } else {
        map.state();
        let sv = std::mem::take(&mut map.sv);
        sv.write(&mut map.b);
        codes = PROFILES.to_vec();
    }
    for (there, code) in [(map.short_circuit, "SC"), (map.placed, "GL")] {
        if there {
            codes.push(code);
        }
    }
    map.unread();
    let [aliases, properties] = map.names(&file.network);
    map.note_of(aliases, "alias(es) of elements not converted");
    map.note_of(properties, "propert(ies) of elements not converted");

    let mut source = SourceData::of("iidm");
    let version = Value::Text(format!("1.{}", file.minor));
    source.values.push(("version".into(), version));
    let ids = &map.ids;
    let records = std::mem::take(&mut map.records).into_iter();
    source.records.extend(records.map(|r| {
        let of = ids.get(&r.key);
        r.at(of)
    }));
    let notes = map.notes.into_iter().map(|(text, n)| match n {
        0 => text,
        n => format!("{n} {text}"),
    });
    let notes = notes.collect();
    let description = format!("Converted from the IIDM file {stem} by cimoxide-import");
    let header = Header {
        scenario_time: file.network.get("caseDate").and_then(utc),
        ..Header::new("iidm", description, options)
    };
    let Finished { ds, models } = map.b.finish(&header, &codes);
    Ok(Model {
        ds,
        stem: stem.to_string(),
        profiles: codes,
        notes,
        models,
        source,
    })
}

/// `2013-01-15T17:45:00Z` for `2013-01-15T18:45:00.000+01:00`.
fn utc(time: &str) -> Option<String> {
    let number = |range: std::ops::Range<usize>| {
        let digits = time.get(range)?;
        let all = digits.bytes().all(|b| b.is_ascii_digit());
        all.then(|| digits.parse::<i64>().ok())?
    };
    let [year, month, day] = [number(0..4)?, number(5..7)?, number(8..10)?];
    let [hour, minute, second] = [number(11..13)?, number(14..16)?, number(17..19)?];
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 24 {
        return None;
    }
    let rest = time.get(19..)?;
    let zone = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes() {
        [] | [b'Z'] => 0,
        [sign @ (b'+' | b'-'), ..] => {
            let at = time.len() - zone.len();
            let minutes = number(at + 1..at + 3)? * 60 + number(at + 4..at + 6)?;
            if *sign == b'-' { -minutes } else { minutes }
        }
        _ => return None,
    };
    // Days since 1970 and back, by years that begin in March.
    let y = year - i64::from(month <= 2);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + of_year;
    let all = days * 1440 + hour * 60 + minute - offset;
    let (days, minutes) = (all.div_euclid(1440), all.rem_euclid(1440));
    let era = days.div_euclid(146_097);
    let d = days.rem_euclid(146_097);
    let y = (d - d / 1460 + d / 36_524 - d / 146_096) / 365;
    let d = d - (365 * y + y / 4 - y / 100);
    let m = (5 * d + 2) / 153;
    let (day, month) = (d - (153 * m + 2) / 5 + 1, (m + 2) % 12 + 1);
    let year = y + era * 400 + i64::from(month <= 2);
    let (hour, minute) = (minutes / 60, minutes % 60);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_brought_to_utc() {
        let of = |t: &str| utc(t).unwrap_or_default();
        assert_eq!(of("2013-01-15T18:45:00.000+01:00"), "2013-01-15T17:45:00Z");
        assert_eq!(of("2024-03-01T00:30:07+01:00"), "2024-02-29T23:30:07Z");
        assert_eq!(of("2023-12-31T23:30:00-01:30"), "2024-01-01T01:00:00Z");
        assert_eq!(of("2030-01-02T09:00:00.000Z"), "2030-01-02T09:00:00Z");
        assert_eq!(of("2000-02-29T12:00:00"), "2000-02-29T12:00:00Z");
        for bad in ["", "2013", "2013-13-01T00:00:00Z", "2013-01-15T18:45:00é+1"] {
            assert_eq!(utc(bad), None, "{bad}");
        }
    }

    #[test]
    fn no_id_makes_the_key_of_what_belongs_to_another() {
        assert_eq!(key_of("A"), "id:A");
        assert_ne!(key_of("A:t1"), format!("{}:t1", key_of("A")));
        let uuid = "3a3b27be-b18b-4385-b557-6735d733baf0";
        assert_eq!(key_of(&format!("_{uuid}")), uuid);
    }
}
