//! A DGS file as a CGMES model: EQ, SSH and TP, SC where types have
//! short-circuit data, SV where the file has a load flow's voltages, and GL and
//! DL where it has coordinates and diagrams.
//!
//! PowerFactory's model is node-breaker, as CGMES's is, so most of it maps one
//! to one:
//!
//! - **Terminals** (`ElmTerm`) are `ConnectivityNode`s, busbars among them
//!   `BusbarSection`s too. The topological nodes are what the closed switches
//!   join, so a switch between two terminals leaves both.
//! - **Cubicles** (`StaCubic`) say what is at a terminal and at which of its
//!   sides. A switch in one (`StaSwitch`) is a switch between the terminal's
//!   node and one of the cubicle's own. [`Options::breakers`] adds none: the
//!   file has its own.
//! - **Sites, substations and secondary substations** are `Substation`s, the
//!   outermost where one is in another. Terminals in none are joined by what
//!   needs to be inside one, transformers and couplers, which join two
//!   substations of the file where they are between them, too.
//! - **Types** (`Typ…`) have the nameplate values, elements (`Elm…`) what
//!   differs between two of a type; both make one object here.
//! - **A switched-off element** (`outserv`) keeps its switches as they are and is
//!   disconnected at its terminals.
//!
//! [`super::lines`], [`super::transformers`], [`super::injections`] and
//! [`super::dc`] have the rest of the grid, [`super::pictures`] GL and DL.
//!
//! An object's mRID is of its class and the names of the folders it is in, down
//! to its own: DGS has no lasting identifier, and its row numbers change with
//! each export.
//!
//! What the file has and the model does not is noted, by class.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::parse::{DgsError, File, Object};
use crate::build::{Builder, Finished, Header};
use crate::grid::{self, SvState, UnionFind, kv_text, positive, terminal};
use crate::source::Value;
use crate::{Model, Options, SourceData, SourceRecord};

/// The base of the least impedance a branch gets, per unit of 100 MVA: no solver
/// takes none.
const LEAST_X: f64 = 1e-5;

/// Where an AC terminal is.
#[derive(Clone, Debug, Default)]
pub(super) struct Place {
    pub kv: f64,
    pub vl: String,
    pub bv: String,
    pub substation: String,
    pub region: String,
}

/// A node: a terminal's own, or that of a cubicle behind its switch.
pub(super) struct Point {
    /// Its terminal, by place in [`Map::terms`].
    pub term: usize,
    pub key: String,
    pub name: String,
}

/// A terminal of the file.
pub(super) struct Term {
    /// Its object.
    pub object: usize,
    pub kv: f64,
    pub dc: bool,
    pub on: bool,
}

/// One side of an element.
#[derive(Clone, Copy, Debug)]
pub(super) struct End {
    /// The node it is at.
    pub point: usize,
    /// The cubicle, an object.
    pub cubicle: usize,
}

/// A switch between two nodes.
pub(super) struct Joint {
    pub object: usize,
    pub points: [usize; 2],
    pub open: bool,
}

pub(super) struct Map<'a> {
    pub file: &'a File,
    pub b: Builder,
    pub sv: SvState,
    by_id: HashMap<&'a str, Vec<usize>>,
    /// Each object's key.
    pub keys: Vec<String>,
    pub terms: Vec<Term>,
    pub points: Vec<Point>,
    /// The first node of the topological node each is in.
    pub root: Vec<usize>,
    /// Each object's sides, by their number.
    pub ends: HashMap<usize, BTreeMap<i64, End>>,
    pub joints: Vec<Joint>,
    /// By terminal; empty for a DC one.
    pub places: Vec<Place>,
    /// Each node's `ConnectivityNode` and `TopologicalNode`.
    pub nodes: Vec<[String; 2]>,
    base_voltages: BTreeMap<String, String>,
    /// What an object of the file became.
    pub ids: HashMap<usize, String>,
    /// The CIM terminals, by an object and its side.
    pub terminals: HashMap<(usize, i64), String>,
    /// The terminal that stands for a topological node in a control: a
    /// busbar's, or else the first.
    pub standing: HashMap<usize, String>,
    /// kV and degrees at a topological node, where the file has them.
    pub volts: HashMap<usize, (f64, f64)>,
    /// The topological nodes joined by a branch in service, and the hours of the
    /// vector group from the first to the second.
    pub joins: Vec<(usize, usize, i64)>,
    /// The topological nodes with a machine that sets the angle.
    pub references: Vec<usize>,
    /// The controls that hold a node's voltage, with their kV.
    controls: HashMap<usize, (String, f64)>,
    /// The lines of DC grids, with a circuit's ohms.
    pub dc_lines: Vec<(usize, f64)>,
    /// What the tap changers are to hold.
    pub controls_of_taps: Vec<super::transformers::TapControl>,
    /// Current limits' type, once there is one.
    patl: Option<String>,
    pub short_circuit: bool,
    /// Whether the PH has something.
    pub by_phase: bool,
    pub frequency: f64,
    notes: Vec<(String, usize)>,
    /// The objects that something was left out of, or that were left out.
    lost: BTreeSet<usize>,
}

/// The classes whose objects are converted, or read for those that are.
/// The note on a cubicle of fewer phases than what it connects becomes.
pub const BALANCED: &str = "side(s) of elements at one or two phases only: written as balanced over three, with the \
     same power";

const READ: &[&str] = &[
    "ElmAsm",
    "ElmBranch",
    "ElmCoup",
    "ElmGenstat",
    "ElmGndswt",
    "ElmLne",
    "ElmLnesec",
    "ElmLod",
    "ElmLodmv",
    "ElmNet",
    "ElmScap",
    "ElmShnt",
    "ElmSind",
    "ElmSite",
    "ElmSubstat",
    "ElmSvs",
    "ElmSym",
    "ElmTapctrl",
    "ElmTerm",
    "ElmTow",
    "ElmTr2",
    "ElmTr3",
    "ElmTrfstat",
    "ElmVac",
    "ElmVsc",
    "ElmVscmono",
    "ElmXnet",
    "ElmZpu",
    "IntFolder",
    "IntGrf",
    "IntGrfcon",
    "IntGrfnet",
    "IntQlim",
    "StaCubic",
    "StaSwitch",
];

/// What a class the model has no place for is about.
fn kind_of(class: &str) -> &'static str {
    match class {
        "ElmComp" | "ElmDsl" | "ElmStactrl" | "ElmSecctrl" | "ElmPhi__pll" | "ElmPhi"
        | "IntTemplate" | "ElmFile" | "ElmMdl" => "controllers and their models",
        c if c.starts_with("Blk") || c.starts_with("ElmVco") => "controllers and their models",
        "ElmFeeder" | "ElmZone" | "ElmArea" | "ElmOwner" | "ElmOperator" | "ElmBmu" => {
            "feeders, zones and areas"
        }
        "ElmRelay" => "protection and measurement",
        c if c.starts_with("Sta") => "protection and measurement",
        c if c.starts_with("Cha") || c.starts_with("Int") || c.starts_with("Com") => {
            "characteristics, settings and references"
        }
        _ => "elements of the grid",
    }
}

impl<'a> Map<'a> {
    fn new(file: &'a File, stem: &str) -> Self {
        let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, o) in file.objects.iter().enumerate() {
            by_id.entry(&o.id).or_default().push(i);
        }
        let mut map = Self {
            file,
            b: Builder::new(stem),
            sv: SvState::default(),
            by_id,
            keys: Vec::new(),
            terms: Vec::new(),
            points: Vec::new(),
            root: Vec::new(),
            ends: HashMap::new(),
            joints: Vec::new(),
            places: Vec::new(),
            nodes: Vec::new(),
            base_voltages: BTreeMap::new(),
            ids: HashMap::new(),
            terminals: HashMap::new(),
            standing: HashMap::new(),
            volts: HashMap::new(),
            joins: Vec::new(),
            references: Vec::new(),
            controls: HashMap::new(),
            controls_of_taps: Vec::new(),
            dc_lines: Vec::new(),
            patl: None,
            short_circuit: false,
            by_phase: false,
            frequency: 50.0,
            notes: Vec::new(),
            lost: BTreeSet::new(),
        };
        let mut paths: HashMap<usize, String> = HashMap::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        for (i, o) in file.objects.iter().enumerate() {
            let key = format!("{}:{}", o.class(), map.path(i, &mut paths));
            let n = seen.entry(key.clone()).or_default();
            *n += 1;
            map.keys.push(match *n {
                1 => key,
                // The row number is all that tells it from the other.
                n => format!("{key}#{n}"),
            });
        }
        map
    }

    /// Counts `text`, a note that begins with how many it is of.
    pub fn note(&mut self, text: &str) {
        self.note_of(1, text);
    }

    /// As [`note`](Self::note), of the object `i`, whose row is kept: which
    /// columns say what was left out depends on who exported the file.
    pub fn lose(&mut self, i: usize, text: &str) {
        self.note(text);
        self.lost.insert(i);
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

    pub fn object(&self, i: usize) -> &'a Object {
        &self.file.objects[i]
    }

    /// The objects of `class`, in the file's order.
    pub fn of(&self, class: &str) -> Vec<usize> {
        let objects = self.file.objects.iter().enumerate();
        objects
            .filter(|(_, o)| o.class() == class)
            .map(|(i, _)| i)
            .collect()
    }

    /// The object `column` of `i` names, of a class that starts with `class`.
    /// Files made by hand number objects of two classes alike.
    pub fn refer(&self, i: usize, column: &str, class: &str) -> Option<usize> {
        self.named(self.object(i).text(column)?, class)
    }

    pub fn named(&self, id: &str, class: &str) -> Option<usize> {
        let of = self.by_id.get(id)?;
        of.iter()
            .copied()
            .find(|&i| self.object(i).class().starts_with(class))
    }

    /// The folder `i` is in.
    fn parent(&self, i: usize) -> Option<usize> {
        self.refer(i, "fold_id", "").filter(|&p| p != i)
    }

    /// What `i` is in, from the inside out.
    pub(super) fn folders(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        // No file nests this deep, but one could go round in circles.
        std::iter::successors(self.parent(i), |&p| self.parent(p)).take(50)
    }

    fn path(&self, i: usize, known: &mut HashMap<usize, String>) -> String {
        if let Some(path) = known.get(&i) {
            return path.clone();
        }
        let above: Vec<usize> = self.folders(i).collect();
        let mut path = String::new();
        for &k in above.iter().rev() {
            path.push_str(self.object(k).name());
            path.push('\\');
        }
        // Only what others are in is asked for again.
        if let Some(&p) = above.first() {
            known.insert(p, path.trim_end_matches('\\').to_string());
        }
        path.push_str(self.object(i).name());
        path
    }

    /// An object's name, or what it is where it has none.
    pub fn name(&self, i: usize) -> String {
        let o = self.object(i);
        match o.name() {
            "" => format!("{} {}", o.class(), o.id),
            name => name.split_whitespace().collect::<Vec<_>>().join(" "),
        }
    }

    // --- Nodes ---

    /// The terminals, what is at them, and which of their nodes are one.
    fn topology(&mut self) {
        let mut at: HashMap<usize, usize> = HashMap::new();
        for i in self.of("ElmTerm") {
            let o = self.object(i);
            let dc = o.is("systype");
            let mut kv = o.or("uknom", 0.0).abs();
            if !positive(kv) {
                self.note("terminal(s) without a nominal voltage: taken as 1 kV");
                kv = 1.0;
            }
            let on = !o.is("outserv");
            if !on {
                self.note("terminal(s) out of service: what is at them is disconnected");
            }
            at.insert(i, self.terms.len());
            self.points.push(Point {
                term: self.terms.len(),
                key: self.keys[i].clone(),
                name: self.name(i),
            });
            self.terms.push(Term {
                object: i,
                kv,
                dc,
                on,
            });
        }
        let mut switches: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in self.of("StaSwitch") {
            if let Some(cubicle) = self.refer(i, "fold_id", "StaCubic") {
                switches.entry(cubicle).or_default().push(i);
            }
        }
        for i in self.of("StaCubic") {
            let o = self.object(i);
            let term = self.refer(i, "fold_id", "ElmTerm").map(|t| at[&t]);
            let Some(id) = o.text("obj_id") else {
                self.lose(i, "cubicle(s) with nothing connected left out");
                continue;
            };
            let (Some(term), Some(element)) = (term, self.named(id, "Elm")) else {
                self.lose(
                    i,
                    "cubicle(s) at a terminal, or connecting an element, that the file does not \
                     have: left out",
                );
                continue;
            };
            let sides = self.ends.entry(element).or_default();
            let mut side = o.int("obj_bus").unwrap_or(0);
            if side < 0 {
                side = (0..).find(|k| !sides.contains_key(k)).expect("a side");
            }
            if sides.contains_key(&side) {
                self.lose(
                    i,
                    "cubicle(s) connecting a side of an element that another one connects",
                );
                continue;
            }
            sides.insert(
                side,
                End {
                    point: term,
                    cubicle: i,
                },
            );
            let mut point = term;
            for &switch in switches.get(&i).into_iter().flatten() {
                let next = self.points.len();
                self.points.push(Point {
                    term,
                    key: format!("{}:node", self.keys[switch]),
                    name: format!("{} {}", self.points[term].name, self.name(i)),
                });
                self.joints.push(Joint {
                    object: switch,
                    points: [point, next],
                    open: self.object(switch).int("on_off") == Some(0),
                });
                point = next;
            }
            if point != term {
                let end = End { point, cubicle: i };
                self.ends.entry(element).or_default().insert(side, end);
            }
            // What is at one phase and has phases in the CIM is written so.
            let phases = o.text("cPhInfo").unwrap_or("abc");
            let class = self.object(element).class();
            let has_phases = ["ElmLod", "ElmLodmv", "ElmGenstat"].contains(&class);
            if ["ab", "bc", "ac", "ca"].contains(&phases.trim_end_matches('N'))
                || self.phase_at(i).is_some() && !has_phases
            {
                self.lose(i, BALANCED);
            }
        }
        for i in self.of("ElmCoup") {
            let sides = self.ends.get(&i);
            let Some([a, b]) = sides.and_then(|s| Some([s.get(&0)?.point, s.get(&1)?.point]))
            else {
                self.lose(i, "coupler(s) not connected at both sides left out");
                continue;
            };
            if self.dc(a) != self.dc(b) {
                self.lose(i, "coupler(s) between an AC and a DC terminal left out");
                continue;
            }
            self.joints.push(Joint {
                object: i,
                points: [a, b],
                open: self.object(i).int("on_off") == Some(0),
            });
        }
        let mut sets = UnionFind::new(self.points.len());
        for j in self.joints.iter().filter(|j| !j.open) {
            sets.union(j.points[0], j.points[1]);
        }
        self.root = (0..self.points.len()).map(|p| sets.find(p)).collect();
    }

    /// Which of the phases a, b and c the cubicle `i` connects, where it is one.
    pub fn phase_at(&self, i: usize) -> Option<usize> {
        let phases = self.object(i).text("cPhInfo")?.trim_end_matches('N');
        ["a", "b", "c"].iter().position(|f| *f == phases)
    }

    pub fn dc(&self, point: usize) -> bool {
        self.terms[self.points[point].term].dc
    }

    pub fn place(&self, point: usize) -> &Place {
        &self.places[self.points[point].term]
    }

    /// The sides `sides` of `i`, at AC terminals all. Notes an element of `what`
    /// that has not each.
    pub fn sides<const N: usize>(&mut self, i: usize, what: &str) -> Option<[End; N]> {
        let found = self.ends.get(&i);
        let ends: Option<Vec<End>> = (0..N as i64)
            .map(|side| found.and_then(|sides| sides.get(&side).copied()))
            .collect();
        // One side is what there is, whatever its number.
        let ends = match (ends, found) {
            (None, Some(sides)) if N == 1 => sides.values().next().map(|end| vec![*end]),
            (ends, _) => ends,
        };
        let Some(ends) = ends else {
            self.lose(i, &format!("{what} not connected at every side left out"));
            return None;
        };
        if ends.iter().any(|end| self.dc(end.point)) {
            self.lose(i, &format!("{what} at a DC terminal left out"));
            return None;
        }
        ends.try_into().ok()
    }

    /// Whether `i` is in service, with its terminals.
    pub fn on(&self, i: usize, ends: &[End]) -> bool {
        let at_service = |end: &End| self.terms[self.points[end.point].term].on;
        !self.object(i).is("outserv") && ends.iter().all(at_service)
    }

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

    /// Regions, substations and voltage levels, and which terminal is where.
    fn containers(&mut self, stem: &str) {
        let region = self.b.add("GeographicalRegion", "region", stem);
        let mut regions: HashMap<Option<usize>, String> = HashMap::new();
        let n = self.terms.len();
        self.places = vec![Place::default(); n];

        let mut sets = UnionFind::new(n);
        let mut homes: Vec<Option<usize>> = Vec::with_capacity(n);
        let mut first: HashMap<usize, usize> = HashMap::new();
        for t in 0..n {
            let i = self.terms[t].object;
            let home = self
                .folders(i)
                .filter(|&f| {
                    matches!(
                        self.object(f).class(),
                        "ElmSite" | "ElmSubstat" | "ElmTrfstat"
                    )
                })
                .last();
            if let Some(home) = home.filter(|_| !self.terms[t].dc) {
                sets.union(*first.entry(home).or_insert(t), t);
            }
            homes.push(home);
        }
        for j in &self.joints {
            sets.union(self.points[j.points[0]].term, self.points[j.points[1]].term);
        }
        let mut joined = 0;
        for class in ["ElmTr2", "ElmTr3"] {
            for i in self.of(class) {
                let at: Vec<usize> = (self.ends.get(&i).into_iter().flatten())
                    .map(|(_, end)| self.points[end.point].term)
                    .filter(|&t| !self.terms[t].dc)
                    .collect();
                for w in at.windows(2) {
                    let apart = sets.find(w[0]) != sets.find(w[1]);
                    joined += usize::from(apart && w.iter().all(|&t| homes[t].is_some()));
                    sets.union(w[0], w[1]);
                }
            }
        }
        self.note_of(
            joined,
            "transformer(s) between two substations of the file, which make one of them, as \
             CGMES has a transformer inside a substation",
        );

        // A substation has the name of the file's, or of its busbar of the
        // highest voltage.
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for t in (0..n).filter(|&t| !self.terms[t].dc) {
            groups.entry(sets.find(t)).or_default().push(t);
        }
        for members in groups.values() {
            let home = members.iter().find_map(|&t| homes[t]);
            let busbar = |t: usize| self.object(self.terms[t].object).or("iUsage", 0.0) == 0.0;
            let main = members.iter().copied().max_by(|&a, &b| {
                let rank = |t: usize| (busbar(t), self.terms[t].kv);
                rank(a)
                    .partial_cmp(&rank(b))
                    .expect("voltages compare")
                    .then(b.cmp(&a))
            });
            let main = main.expect("a group has members");
            let of = home.unwrap_or(self.terms[main].object);
            let (key, name) = (format!("substation:{}", self.keys[of]), self.name(of));
            let net = self
                .folders(self.terms[main].object)
                .find(|&f| self.object(f).class() == "ElmNet");
            let area = match regions.get(&net) {
                Some(id) => id.clone(),
                None => {
                    let (key, name) = match net {
                        Some(net) => (self.keys[net].clone(), self.name(net)),
                        None => ("ElmNet:".to_string(), stem.to_string()),
                    };
                    let id = self.b.add("SubGeographicalRegion", &key, &name);
                    self.b.link(&id, "SubGeographicalRegion.Region", &region);
                    if let Some(net) = net {
                        self.ids.insert(net, id.clone());
                    }
                    regions.insert(net, id.clone());
                    id
                }
            };
            let substation = self.b.add("Substation", &key, &name);
            self.b.link(&substation, "Substation.Region", &area);
            for &t in members {
                if let Some(home) = homes[t] {
                    self.ids.insert(home, substation.clone());
                }
            }
            let mut levels: BTreeMap<String, String> = BTreeMap::new();
            for &t in members {
                let kv = self.terms[t].kv;
                let bv = self.base_voltage(kv);
                let text = kv_text(kv);
                let vl = levels.entry(text.clone()).or_insert_with(|| {
                    let b = &mut self.b;
                    let level = format!("level:{key}:{text}");
                    let id = b.add("VoltageLevel", &level, &format!("{name} {text} kV"));
                    b.link(&id, "VoltageLevel.Substation", &substation);
                    b.link(&id, "VoltageLevel.BaseVoltage", &bv);
                    id
                });
                self.places[t] = Place {
                    kv,
                    vl: vl.clone(),
                    bv,
                    substation: substation.clone(),
                    region: area.clone(),
                };
            }
        }
    }

    /// The AC nodes, busbars and switches.
    fn nodes(&mut self) {
        self.nodes = vec![Default::default(); self.points.len()];
        // The busbar names a topological node, where it has one.
        let mut names: HashMap<usize, (bool, String)> = HashMap::new();
        for (p, point) in self.points.iter().enumerate().take(self.terms.len()) {
            let object = self.object(self.terms[p].object);
            let busbar = object.or("iUsage", 0.0) == 0.0;
            let name = names.entry(self.root[p]);
            let name = name.or_insert_with(|| (busbar, point.name.clone()));
            if busbar && !name.0 {
                *name = (true, point.name.clone());
            }
        }
        let mut topological: HashMap<usize, String> = HashMap::new();
        for p in 0..self.points.len() {
            if self.dc(p) {
                continue;
            }
            let place = self.place(p).clone();
            let root = self.root[p];
            let tn = topological.entry(root).or_insert_with(|| {
                let of = &self.points[root];
                let name = names.get(&root).map_or(&of.name, |(_, name)| name);
                let key = format!("{}:tnode", of.key);
                let id = self.b.add("TopologicalNode", &key, name);
                self.b.link(&id, "TopologicalNode.BaseVoltage", &place.bv);
                self.b
                    .link(&id, "TopologicalNode.ConnectivityNodeContainer", &place.vl);
                id
            });
            let point = &self.points[p];
            let b = &mut self.b;
            let cn = b.add(
                "ConnectivityNode",
                &format!("{}:cn", point.key),
                &point.name,
            );
            b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", &place.vl);
            b.link(&cn, "ConnectivityNode.TopologicalNode", tn);
            self.nodes[p] = [cn, tn.clone()];
        }

        let mut limit_types = None;
        for t in (0..self.terms.len()).filter(|&t| !self.terms[t].dc) {
            let i = self.terms[t].object;
            let o = self.object(i);
            if let Some(u) = o.positive("m:u") {
                let volts = (u * self.terms[t].kv, o.or("m:phiu", 0.0));
                self.volts.entry(self.root[t]).or_insert(volts);
            }
            if o.or("iUsage", 0.0) != 0.0 {
                self.ids.insert(i, self.nodes[t][0].clone());
                continue;
            }
            let (key, name) = (self.keys[i].clone(), self.name(i));
            let id = self.b.add("BusbarSection", &key, &name);
            let vl = &self.places[t].vl;
            self.b.link(&id, "Equipment.EquipmentContainer", vl);
            self.b.flag(&id, "Equipment.inService", true);
            let [cn, tn] = &self.nodes[t];
            let at = terminal(&mut self.b, &id, &key, 1, cn, tn, true);
            self.standing.entry(self.root[t]).or_insert(at.clone());
            self.ids.insert(i, id);
            // 1.1 and 0.9 are what PowerFactory fills in; both or none.
            let limits = [o.positive("vmax"), o.positive("vmin")];
            if let [Some(high), Some(low)] = limits
                && high > low
            {
                let kv = self.terms[t].kv;
                let types = limit_types
                    .get_or_insert_with(|| grid::voltage_limit_types(&mut self.b))
                    .clone();
                grid::voltage_limits(
                    &mut self.b,
                    &format!("{key}:limits"),
                    &format!("{name} limits"),
                    &at,
                    &types,
                    (Some(high * kv), Some(low * kv)),
                );
            }
        }

        let joints = std::mem::take(&mut self.joints);
        for j in &joints {
            if self.dc(j.points[0]) {
                continue;
            }
            let i = j.object;
            let class = match self.object(i).text("aUsage") {
                Some("dct") => "Disconnector",
                Some("sdc" | "swt") => "LoadBreakSwitch",
                Some("dcb") => "DisconnectingCircuitBreaker",
                _ => "Breaker",
            };
            let (key, mut name) = (self.keys[i].clone(), self.name(i));
            if self.object(i).class() == "StaSwitch" {
                // PowerFactory calls each of them `Switch`.
                name = format!("{} {name}", self.points[j.points[1]].name);
            }
            let vl = self.place(j.points[0]).vl.clone();
            let b = &mut self.b;
            let id = b.add(class, &key, &name);
            b.link(&id, "Equipment.EquipmentContainer", &vl);
            b.flag(&id, "Equipment.inService", true);
            b.flag(&id, "Switch.normalOpen", j.open);
            b.flag(&id, "Switch.open", j.open);
            b.flag(&id, "Switch.locked", false);
            b.flag(&id, "Switch.retained", false);
            self.sv.switches.push((id.clone(), j.open));
            for (k, &p) in j.points.iter().enumerate() {
                let [cn, tn] = &self.nodes[p];
                let t = terminal(&mut self.b, &id, &key, k + 1, cn, tn, true);
                self.standing.entry(self.root[p]).or_insert(t.clone());
                self.terminals.insert((i, k as i64), t);
            }
            self.ids.insert(i, id);
        }
        self.joints = joints;
    }

    // --- What the equipment shares ---

    /// Terminal `seq` of equipment `id`, which is what became of side `side` of
    /// `i`.
    pub fn connect(
        &mut self,
        (i, id, key): (usize, &str, &str),
        (side, seq): (i64, usize),
        end: End,
        on: bool,
    ) -> String {
        let [cn, tn] = &self.nodes[end.point];
        let t = terminal(&mut self.b, id, key, seq, cn, tn, on);
        self.standing
            .entry(self.root[end.point])
            .or_insert(t.clone());
        self.terminals.entry((i, side)).or_insert(t.clone());
        t
    }

    /// The equipment `i` becomes, of `class`, in `container`.
    pub fn equipment(&mut self, i: usize, class: &str, container: &str, on: bool) -> String {
        let id = self.b.add(class, &self.keys[i], &self.name(i));
        self.b.link(&id, "Equipment.EquipmentContainer", container);
        self.b.flag(&id, "Equipment.inService", on);
        self.sv.status.push((id.clone(), on));
        self.ids.insert(i, id.clone());
        id
    }

    /// The voltage at a node per unit, where the file has it, or else 1.
    pub fn vm(&self, point: usize) -> f64 {
        let kv = self.terms[self.points[point].term].kv;
        let volts = self.volts.get(&self.root[point]);
        volts.map_or(1.0, |(v, _)| v / kv)
    }

    /// The control holding the voltage where `end` is at `kv`, one per
    /// topological node.
    pub fn holds(&mut self, end: End, kv: f64) -> String {
        let root = self.root[end.point];
        if let Some((id, held)) = self.controls.get(&root) {
            let (id, held) = (id.clone(), *held);
            if (held - kv).abs() > 1e-6 * kv {
                // The row of what the cubicle connects has the other set point.
                let of = self.object(end.cubicle).text("obj_id");
                self.lost.extend(of.and_then(|id| self.named(id, "Elm")));
                self.note(
                    "machine(s) hold a node's voltage together with another of a different set \
                     point: the first one's is used",
                );
            }
            return id;
        }
        let of = &self.points[root];
        let (key, name) = (
            format!("{}:control", of.key),
            format!("{} voltage", of.name),
        );
        let at = self.standing[&root].clone();
        let id = grid::voltage_control(&mut self.b, &key, &name, &at, kv);
        self.controls.insert(root, (id.clone(), kv));
        id
    }

    /// The permanent limit of `amps` at `terminal`, number `k` of `i`'s.
    pub fn limit(&mut self, i: usize, k: usize, terminal: &str, amps: f64) {
        let b = &mut self.b;
        let kind = self
            .patl
            .get_or_insert_with(|| grid::limit_type(b, "PATL", None))
            .clone();
        let key = format!("{}:limits{k}", self.keys[i]);
        let name = format!("{} limits", self.name(i));
        let set = grid::limit_set(&mut self.b, &key, &name, terminal);
        grid::current_limit(
            &mut self.b,
            &format!("{key}:PATL"),
            "PATL",
            &set,
            &kind,
            amps,
        );
    }

    /// The least reactance a branch at `kv` gets.
    pub fn least_x(kv: f64) -> f64 {
        LEAST_X * kv * kv / 100.0
    }

    // --- The state ---

    /// Voltages and islands. An island is of nodes with a voltage: the others
    /// had none in the load flow either.
    fn state(&mut self) {
        let without = (0..self.points.len())
            .filter(|&p| self.root[p] == p && !self.dc(p) && !self.volts.contains_key(&p))
            .count();
        self.note_of(
            without,
            "node(s) without a voltage in the file left out of the SV",
        );
        let mut roots: Vec<usize> = self.volts.keys().copied().collect();
        roots.sort_unstable();
        let mut sets = UnionFind::new(self.points.len());
        let mut next: HashMap<usize, Vec<(usize, i64)>> = HashMap::new();
        for &(a, b, hours) in &self.joins {
            sets.union(a, b);
            next.entry(a).or_default().push((b, hours));
            next.entry(b).or_default().push((a, -hours));
        }
        let mut islands: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for r in roots {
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
            let marked = self.references.iter().find(|r| members.contains(r));
            // Where none is marked, the load flow's own choice has the angle 0.
            let zero = || members.iter().find(|r| self.volts[r].1.abs() < 1e-6);
            let reference = marked.or_else(zero);
            if let Some(r) = reference {
                let tn = &self.nodes[*r][1];
                self.b
                    .link(&id, "TopologicalIsland.AngleRefTopologicalNode", tn);
            }

            // The file's angles have the turn of each transformer's vector group,
            // which a balanced load flow on a CGMES model leaves out.
            let start = *reference.unwrap_or(&first);
            let mut turned: HashMap<usize, i64> = HashMap::from([(start, 0)]);
            let mut open = vec![start];
            while let Some(node) = open.pop() {
                for &(to, hours) in next.get(&node).into_iter().flatten() {
                    if !turned.contains_key(&to) {
                        turned.insert(to, (turned[&node] + hours).rem_euclid(12));
                        open.push(to);
                    }
                }
            }
            for r in members {
                let (kv, mut degrees) = self.volts[&r];
                let hours = turned.get(&r).copied().unwrap_or(0);
                if hours != 0 {
                    degrees = (degrees + 30.0 * hours as f64 + 180.0).rem_euclid(360.0) - 180.0;
                }
                let tn = self.nodes[r][1].clone();
                self.sv.voltage.push((tn, kv, degrees));
            }
        }
    }

    /// Notes the classes that are not converted, with how many of each.
    fn unread(&mut self) {
        let mut counts: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
        for (i, o) in self.file.objects.iter().enumerate() {
            let class = o.class();
            // Types that nothing uses are no loss, and a graphic is its
            // diagram's.
            if !READ.contains(&class) && !class.starts_with("Typ") {
                let of = counts.entry(kind_of(class)).or_default();
                *of.entry(class).or_default() += 1;
                self.lost.insert(i);
            }
        }
        for (kind, classes) in counts {
            let all: usize = classes.values().sum();
            let list: Vec<String> = classes.iter().map(|(c, n)| format!("{n} {c}")).collect();
            let text = format!("{kind} not converted: {}", list.join(", "));
            self.note_of(all, &text);
        }
    }
}

pub fn convert(file: &File, stem: &str, options: &Options) -> Result<Model, DgsError> {
    let mut map = Map::new(file, stem);
    // The grid's, or else what the types are for.
    let frequency = |class: &str| {
        let of = map.of(class).into_iter();
        of.filter_map(|i| map.object(i).positive("frnom")).next()
    };
    let found = ["ElmNet", "TypLne", "TypTr2", "TypTr3"]
        .into_iter()
        .find_map(frequency);
    map.frequency = found.unwrap_or(50.0);
    map.topology();
    if map.terms.is_empty() {
        return Err(DgsError::Unsupported(
            "the file has no terminal (ElmTerm), so no grid".into(),
        ));
    }
    map.containers(stem);
    map.nodes();
    map.lines();
    map.transformers();
    map.injections();
    map.direct_current();
    map.tap_controls();
    if map.references.is_empty() {
        map.notes.push((
            "the file marks no reference machine, which PowerFactory then chooses itself".into(),
            0,
        ));
    }
    let geographic = map.coordinates();
    let diagrams = map.diagrams();

    let mut codes = vec!["EQ", "SSH", "TP"];
    if map.volts.is_empty() {
        map.notes.push((
            "the file has no load flow's voltages: no SV is written".into(),
            0,
        ));
    } else {
        map.state();
        let sv = std::mem::take(&mut map.sv);
        sv.write(&mut map.b);
        codes.push("SV");
    }
    for (code, there) in [
        ("SC", map.short_circuit),
        ("GL", geographic),
        ("DL", diagrams),
        (cimmodel::phases::CODE, map.by_phase),
    ] {
        if there {
            codes.push(code);
        }
    }
    map.note_of(file.deleted, "row(s) that delete an object left out");
    map.note_of(
        file.long,
        "row(s) with more values than their table has columns: those beyond left out",
    );
    map.unread();

    let mut source = SourceData::of("dgs");
    if let Some(version) = &file.version {
        let version = Value::Text(version.clone());
        source.values.push(("Version".into(), version));
    }
    source.records.extend(map.lost.iter().map(|i| {
        let o = &file.objects[*i];
        SourceRecord::new(o.class(), &o.id, file.row(o)).at(map.ids.get(i))
    }));
    let notes = std::mem::take(&mut map.notes);
    let notes = notes.into_iter().map(|(text, n)| match n {
        0 => text,
        n => format!("{n} {text}"),
    });
    let notes = notes.collect();
    let description = format!("Converted from the DGS file {stem} by cimoxide-import");
    let header = Header::new("dgs", description, options);
    let Finished { ds, models } = map.b.finish(&header, &codes);
    Ok(Model {
        ds,
        stem: stem.to_string(),
        profiles: codes.to_vec(),
        notes,
        models,
        source,
    })
}
