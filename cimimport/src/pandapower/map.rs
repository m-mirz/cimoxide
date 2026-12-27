//! A pandapower network as a CGMES model: EQ, SSH and TP, and SV where the file
//! has a load flow's results, SC and GL where it has something for them.
//!
//! pandapower's buses are nodes, joined by switches, so most of it maps one to
//! one:
//!
//! - **Buses** are `ConnectivityNode`s, those of type `b` `BusbarSection`s too. The
//!   topological nodes are what the closed switches between buses join.
//! - **Switches** between two buses are switches; one between a bus and a line or
//!   transformer is between the bus's node and one of the branch's own there, so
//!   that a line stays energised from its other end where it is open.
//!   [`Options::breakers`] adds none: the file has its own.
//! - **Substations** are what needs to be inside one: buses joined by a
//!   transformer or a switch. pandapower has none.
//! - **What is out of service** is so in SSH, and what is at a bus out of service is
//!   disconnected.
//!
//! [`super::branches`], [`super::injections`], [`super::facts`] and [`super::dc`] have the rest of the
//! grid, [`super::sequence`] what a short-circuit calculation needs besides, and
//! [`super::places`] where it is.
//!
//! An object's mRID is of its table and its row's index, unless the network was
//! read from CGMES and still has the one of the same object.
//!
//! What the file has and the model does not is noted by table, with the columns.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value as Json;

use super::injections;
use super::parse::{Network, PandapowerError, Row};
use crate::build::{Builder, Finished, Header, is_uuid};
use crate::grid::{self, SvState, UnionFind, kv_text, positive, station_name, terminal};
use crate::source::Value;
use crate::{Model, Options, SourceData, SourceRecord};

/// The least reactance a branch gets, per unit of 100 MVA: no solver takes none.
const LEAST_X: f64 = 1e-5;

/// Where a bus is.
#[derive(Clone, Debug, Default)]
pub(super) struct Place {
    pub vl: String,
    pub bv: String,
    pub substation: String,
}

pub(super) struct Bus<'a> {
    pub row: Row<'a>,
    pub kv: f64,
    pub on: bool,
}

/// A node: a bus's own, or that of a branch behind its switch.
struct Point {
    /// Its bus, by place in [`Map::buses`].
    bus: usize,
    key: String,
    name: String,
}

/// A switch between two nodes.
struct Joint<'a> {
    row: Row<'a>,
    points: [usize; 2],
    open: bool,
}

/// Nodes in sets, and how many hours each lags the root of its own: what the
/// vector groups of the transformers between them make of the angle.
struct Turns {
    parent: Vec<usize>,
    hours: Vec<i64>,
}

impl Turns {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            hours: vec![0; n],
        }
    }

    /// The root of `i` and the hours `i` lags it.
    fn find(&self, mut i: usize) -> (usize, i64) {
        let mut hours = 0;
        while self.parent[i] != i {
            hours += self.hours[i];
            i = self.parent[i];
        }
        (i, hours.rem_euclid(12))
    }

    /// Joins `a` and `b`, which lags it by `hours`. False where they are joined
    /// already and lag otherwise.
    fn join(&mut self, a: usize, b: usize, hours: i64) -> bool {
        let ((ra, ha), (rb, hb)) = (self.find(a), self.find(b));
        let lag = (ha + hours - hb).rem_euclid(12);
        if ra == rb {
            return lag == 0;
        }
        // The lower root wins, so that a set is called after its first node.
        if ra < rb {
            (self.parent[rb], self.hours[rb]) = (ra, lag);
        } else {
            (self.parent[ra], self.hours[ra]) = (rb, -lag);
        }
        true
    }
}

pub(super) struct Map<'a> {
    pub net: &'a Network,
    pub b: Builder,
    pub sv: SvState,
    pub buses: Vec<Bus<'a>>,
    bus_at: HashMap<&'a str, usize>,
    points: Vec<Point>,
    /// The first node of the topological node each is in.
    pub root: Vec<usize>,
    /// The node of a branch behind its switch, by its table, its index and the bus.
    behind: HashMap<(&'static str, String, usize), usize>,
    joints: Vec<Joint<'a>>,
    /// By bus.
    places: Vec<Place>,
    pub region: String,
    /// Each node's `ConnectivityNode` and `TopologicalNode`.
    nodes: Vec<[String; 2]>,
    base_voltages: BTreeMap<String, String>,
    /// The terminal that stands for a topological node in a control: a busbar's,
    /// or else the first.
    standing: HashMap<usize, String>,
    /// kV and degrees at a topological node, where the file has them.
    pub volts: HashMap<usize, (f64, f64)>,
    /// Whether something belongs in the SC, such as a transformer's clock.
    pub short_circuit: bool,
    /// The branches whose zero sequence the file does not have.
    pub unsaid: usize,
    /// Whether the GL has positions.
    pub placed: bool,
    /// Whether the PH has something.
    pub by_phase: bool,
    turns: Turns,
    /// The topological nodes with something that sets the angle.
    pub references: Vec<usize>,
    /// The controls that hold a node's voltage, with their kV.
    controls: HashMap<usize, (String, f64)>,
    /// Current limits' type, once there is one.
    patl: Option<String>,
    /// What a row became, by its table and index.
    pub ids: HashMap<(String, String), String>,
    /// The mRIDs taken from the file.
    called: HashSet<String>,
    notes: Vec<(String, usize)>,
    /// The rows left out as a whole, or of which something was, by the places of
    /// their table and in it.
    lost: BTreeSet<(usize, usize)>,
    /// The columns of a row that are read and still have more than the model.
    kept: BTreeMap<(usize, usize), Vec<&'static str>>,
}

/// The columns that are read, by table. What another has goes to the source data.
const READ: &[(&str, &[&str])] = &[
    (
        "bus",
        &[
            "name",
            "vn_kv",
            "type",
            "geo",
            "in_service",
            "min_vm_pu",
            "max_vm_pu",
        ],
    ),
    (
        "switch",
        &["name", "bus", "element", "et", "type", "closed", "in_ka"],
    ),
    (
        "line",
        &[
            "name",
            "std_type",
            "from_bus",
            "to_bus",
            "length_km",
            "r_ohm_per_km",
            "x_ohm_per_km",
            "c_nf_per_km",
            "g_us_per_km",
            "r0_ohm_per_km",
            "x0_ohm_per_km",
            "c0_nf_per_km",
            "g0_us_per_km",
            "endtemp_degree",
            "geo",
            "max_i_ka",
            "df",
            "parallel",
            "in_service",
        ],
    ),
    (
        "trafo",
        &[
            "name",
            "std_type",
            "hv_bus",
            "lv_bus",
            "sn_mva",
            "vn_hv_kv",
            "vn_lv_kv",
            "vk_percent",
            "vkr_percent",
            "pfe_kw",
            "i0_percent",
            "shift_degree",
            "tap_side",
            "tap_neutral",
            "tap_min",
            "tap_max",
            "tap_step_percent",
            "tap_step_degree",
            "tap_pos",
            "tap_changer_type",
            "id_characteristic_table",
            "tap_dependency_table",
            "tap2_side",
            "tap2_neutral",
            "tap2_min",
            "tap2_max",
            "tap2_step_percent",
            "tap2_step_degree",
            "tap2_pos",
            "tap2_changer_type",
            "vk0_percent",
            "vkr0_percent",
            "mag0_percent",
            "mag0_rx",
            "si0_hv_partial",
            "xn_ohm",
            "rn_ohm",
            "power_station_unit",
            "parallel",
            "df",
            "in_service",
            "vector_group",
        ],
    ),
    (
        "trafo3w",
        &[
            "name",
            "std_type",
            "hv_bus",
            "mv_bus",
            "lv_bus",
            "sn_hv_mva",
            "sn_mv_mva",
            "sn_lv_mva",
            "vn_hv_kv",
            "vn_mv_kv",
            "vn_lv_kv",
            "vk_hv_percent",
            "vk_mv_percent",
            "vk_lv_percent",
            "vkr_hv_percent",
            "vkr_mv_percent",
            "vkr_lv_percent",
            "pfe_kw",
            "i0_percent",
            "shift_mv_degree",
            "shift_lv_degree",
            "tap_side",
            "tap_neutral",
            "tap_min",
            "tap_max",
            "tap_step_percent",
            "tap_step_degree",
            "tap_pos",
            "tap_at_star_point",
            "tap_changer_type",
            "id_characteristic_table",
            "tap_dependency_table",
            "in_service",
            "vector_group",
            "loss_side",
            "vk0_hv_percent",
            "vk0_mv_percent",
            "vk0_lv_percent",
            "vkr0_hv_percent",
            "vkr0_mv_percent",
            "vkr0_lv_percent",
        ],
    ),
    (
        "impedance",
        &[
            "name",
            "from_bus",
            "to_bus",
            "rft_pu",
            "xft_pu",
            "rtf_pu",
            "xtf_pu",
            "gf_pu",
            "bf_pu",
            "gt_pu",
            "bt_pu",
            "rft0_pu",
            "xft0_pu",
            "rtf0_pu",
            "xtf0_pu",
            "gf0_pu",
            "bf0_pu",
            "gt0_pu",
            "bt0_pu",
            "sn_mva",
            "in_service",
        ],
    ),
    (
        "ext_grid",
        &[
            "name",
            "bus",
            "vm_pu",
            "va_degree",
            "in_service",
            "s_sc_max_mva",
            "s_sc_min_mva",
            "rx_max",
            "rx_min",
            "x0x_max",
            "x0x_min",
            "r0x0_max",
            "r0x0_min",
        ],
    ),
    (
        "gen",
        &[
            "name",
            "bus",
            "p_mw",
            "vm_pu",
            "sn_mva",
            "min_q_mvar",
            "max_q_mvar",
            "min_p_mw",
            "max_p_mw",
            "scaling",
            "slack",
            "in_service",
            "vn_kv",
            "power_station_trafo",
            "xdss_pu",
            "rdss_ohm",
            "cos_phi",
            "pg_percent",
        ],
    ),
    (
        "sgen",
        &[
            "name",
            "bus",
            "p_mw",
            "q_mvar",
            "sn_mva",
            "min_q_mvar",
            "max_q_mvar",
            "min_p_mw",
            "max_p_mw",
            "scaling",
            "in_service",
            "k",
            "generator_type",
            "lrc_pu",
            "rx",
            "kappa",
            "max_ik_ka",
        ],
    ),
    (
        "asymmetric_sgen",
        &[
            "name",
            "bus",
            "p_a_mw",
            "p_b_mw",
            "p_c_mw",
            "q_a_mvar",
            "q_b_mvar",
            "q_c_mvar",
            "sn_mva",
            "scaling",
            "in_service",
        ],
    ),
    (
        "storage",
        &[
            "name",
            "bus",
            "p_mw",
            "q_mvar",
            "sn_mva",
            "soc_percent",
            "max_e_mwh",
            "min_q_mvar",
            "max_q_mvar",
            "min_p_mw",
            "max_p_mw",
            "scaling",
            "in_service",
        ],
    ),
    (
        "load",
        &[
            "name",
            "bus",
            "p_mw",
            "q_mvar",
            "const_z_p_percent",
            "const_i_p_percent",
            "const_z_q_percent",
            "const_i_q_percent",
            "scaling",
            "in_service",
        ],
    ),
    (
        "asymmetric_load",
        &[
            "name",
            "bus",
            "p_a_mw",
            "p_b_mw",
            "p_c_mw",
            "q_a_mvar",
            "q_b_mvar",
            "q_c_mvar",
            "scaling",
            "in_service",
        ],
    ),
    (
        "dcline",
        &[
            "name",
            "from_bus",
            "to_bus",
            "p_mw",
            "loss_percent",
            "loss_mw",
            "vm_from_pu",
            "vm_to_pu",
            "max_p_mw",
            "min_q_from_mvar",
            "min_q_to_mvar",
            "max_q_from_mvar",
            "max_q_to_mvar",
            "in_service",
        ],
    ),
    ("bus_dc", &["name", "vn_kv", "in_service"]),
    (
        "line_dc",
        &[
            "name",
            "std_type",
            "from_bus_dc",
            "to_bus_dc",
            "length_km",
            "r_ohm_per_km",
            "g_us_per_km",
            "parallel",
            "in_service",
        ],
    ),
    (
        "vsc",
        &[
            "name",
            "bus",
            "bus_dc",
            "r_ohm",
            "x_ohm",
            "r_dc_ohm",
            "pl_dc_mw",
            "control_mode_ac",
            "control_value_ac",
            "control_mode_dc",
            "control_value_dc",
            "controllable",
            "in_service",
            "ref_bus",
        ],
    ),
    (
        "vsc_stacked",
        &[
            "name",
            "bus",
            "bus_dc_plus",
            "bus_dc_minus",
            "r_ohm",
            "x_ohm",
            "r_dc_ohm",
            "pl_dc_mw",
            "control_mode_ac",
            "control_value_ac",
            "control_mode_dc",
            "control_value_dc",
            "controllable",
            "in_service",
        ],
    ),
    (
        "svc",
        &[
            "name",
            "bus",
            "x_l_ohm",
            "x_cvar_ohm",
            "set_vm_pu",
            "thyristor_firing_angle_degree",
            "min_angle_degree",
            "max_angle_degree",
            "controllable",
            "in_service",
        ],
    ),
    (
        "ssc",
        &[
            "name",
            "bus",
            "r_ohm",
            "x_ohm",
            "vm_internal_pu",
            "va_internal_degree",
            "set_vm_pu",
            "controllable",
            "in_service",
        ],
    ),
    (
        "tcsc",
        &[
            "name",
            "from_bus",
            "to_bus",
            "x_l_ohm",
            "x_cvar_ohm",
            "set_p_to_mw",
            "thyristor_firing_angle_degree",
            "min_angle_degree",
            "max_angle_degree",
            "controllable",
            "in_service",
        ],
    ),
    (
        "motor",
        &[
            "name",
            "bus",
            "pn_mech_mw",
            "loading_percent",
            "cos_phi",
            "efficiency_percent",
            "vn_kv",
            "cos_phi_n",
            "efficiency_n_percent",
            "lrc_pu",
            "rx",
            "scaling",
            "in_service",
        ],
    ),
    (
        "shunt",
        &[
            "name",
            "bus",
            "q_mvar",
            "p_mw",
            "vn_kv",
            "step",
            "max_step",
            "id_characteristic_table",
            "step_dependency_table",
            "in_service",
        ],
    ),
    (
        "ward",
        &[
            "name",
            "bus",
            "ps_mw",
            "qs_mvar",
            "qz_mvar",
            "pz_mw",
            "in_service",
        ],
    ),
    (
        "xward",
        &[
            "name",
            "bus",
            "ps_mw",
            "qs_mvar",
            "qz_mvar",
            "pz_mw",
            "r_ohm",
            "x_ohm",
            "vm_pu",
            "in_service",
        ],
    ),
];

/// Tables that rows of others refer to.
const REFERRED: [&str; 2] = ["trafo_characteristic_table", "shunt_characteristic_table"];

/// Whether `v` in `column` is what pandapower fills in, and says nothing.
fn usual(table: &str, column: &str, v: &Json) -> bool {
    match (column, v) {
        ("controllable", Json::Bool(v)) => *v == ["gen", "vsc", "vsc_stacked"].contains(&table),
        ("g_us_per_km", Json::Number(v)) if table == "line_dc" => v.as_f64() == Some(0.0),
        ("reactive_capability_curve" | "oltc" | "power_station_unit", Json::Bool(false)) => true,
        // Its unit says it.
        ("type", Json::String(v)) if ["gen", "sgen", "storage"].contains(&table) => {
            table == "storage" || injections::is_told(v)
        }
        // The PH says it.
        ("type", Json::String(v)) if v == "delta" && table.ends_with("load") => true,
        ("type" | "generator_type", Json::String(v)) => {
            matches!(v.as_str(), "wye" | "current_source" | "")
        }
        ("current_source", Json::Bool(true)) => true,
        ("slack_weight" | "z_ohm", Json::Number(v)) => {
            // 1 at an external grid, 0 elsewhere.
            v.as_f64() == Some(if table == "ext_grid" { 1.0 } else { 0.0 })
        }
        ("max_loading_percent", Json::Number(v)) => v.as_f64() == Some(100.0),
        ("name" | "description", Json::String(v)) => v.is_empty(),
        _ => false,
    }
}

impl<'a> Map<'a> {
    fn new(net: &'a Network, stem: &str) -> Self {
        Self {
            net,
            b: Builder::new(stem),
            sv: SvState::default(),
            buses: Vec::new(),
            bus_at: HashMap::new(),
            points: Vec::new(),
            root: Vec::new(),
            behind: HashMap::new(),
            joints: Vec::new(),
            places: Vec::new(),
            region: String::new(),
            nodes: Vec::new(),
            base_voltages: BTreeMap::new(),
            standing: HashMap::new(),
            volts: HashMap::new(),
            short_circuit: false,
            unsaid: 0,
            placed: false,
            by_phase: false,
            turns: Turns::new(0),
            references: Vec::new(),
            controls: HashMap::new(),
            patl: None,
            ids: HashMap::new(),
            called: HashSet::new(),
            notes: Vec::new(),
            lost: BTreeSet::new(),
            kept: BTreeMap::new(),
        }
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

    /// Counts `text`, a note that begins with how many it is of.
    pub fn note(&mut self, text: &str) {
        self.note_of(1, text);
    }

    /// As [`note`](Self::note), of `row`, which is kept with all it has.
    pub fn lose(&mut self, row: Row, text: &str) {
        self.note(text);
        let of = self.net.tables.iter();
        let table = of.into_iter().position(|t| t.name == row.table.name);
        self.lost.extend(table.map(|t| (t, row.at)));
    }

    /// Counts `text` where `row` has a value in one of `columns`, which are kept
    /// although others of their table are read.
    pub fn keep(&mut self, row: Row, columns: &[&'static str], text: &str) {
        let table = &row.table.name;
        let has = |c: &&&'static str| row.get(c).is_some_and(|v| !usual(table, c, v));
        let columns: Vec<&'static str> = columns.iter().filter(has).copied().collect();
        if columns.is_empty() {
            return;
        }
        self.note(text);
        if let Some(t) = self.net.tables.iter().position(|t| t.name == *table) {
            self.kept.entry((t, row.at)).or_default().extend(columns);
        }
    }

    // --- Nodes ---

    /// The buses and switches, and which nodes are one.
    fn topology(&mut self) {
        for row in self.net.table("bus").rows() {
            let kv = row.positive("vn_kv").unwrap_or_else(|| {
                self.note("bus(es) without a nominal voltage: taken as 1 kV");
                1.0
            });
            let on = row.flag("in_service") != Some(false);
            if !on {
                self.note("bus(es) out of service: what is at them is disconnected");
            }
            self.bus_at.insert(row.index(), self.buses.len());
            self.points.push(Point {
                bus: self.buses.len(),
                key: format!("bus:{}", row.index()),
                name: row.name(),
            });
            self.buses.push(Bus { row, kv, on });
        }
        for row in self.net.table("switch").rows() {
            let (bus, element) = (self.bus_of(row, "bus"), row.refer("element"));
            let (Some(bus), Some(element)) = (bus, element) else {
                self.lose(row, "switch(es) at no bus or element left out");
                continue;
            };
            let branch: Option<(&'static str, &[&str])> = match row.text("et") {
                Some("l") => Some(("line", &["from_bus", "to_bus"])),
                Some("t") => Some(("trafo", &["hv_bus", "lv_bus"])),
                Some("t3") => Some(("trafo3w", &["hv_bus", "mv_bus", "lv_bus"])),
                _ => None,
            };
            let points = match branch {
                None => self.bus_at.get(element.as_str()).map(|&other| [bus, other]),
                Some((table, sides)) => {
                    let of = self.net.table(table).row(&element);
                    let at = |of: &Row| sides.iter().any(|s| self.bus_of(*of, s) == Some(bus));
                    of.filter(at).map(|_| {
                        let next = self.points.len();
                        self.points.push(Point {
                            bus,
                            key: format!("switch:{}", row.index()),
                            name: format!("{} {}", self.points[bus].name, row.name()),
                        });
                        // Two at one side are in series.
                        let before = self.behind.insert((table, element, bus), next);
                        [before.unwrap_or(bus), next]
                    })
                }
            };
            let Some(points) = points.filter(|[a, b]| a != b) else {
                self.lose(
                    row,
                    "switch(es) between a bus and a bus or branch that is not there left out",
                );
                continue;
            };
            let open = row.flag("closed") == Some(false);
            if !open && row.positive("z_ohm").is_some() {
                self.lose(
                    row,
                    "closed switch(es) with an impedance, which CGMES has none of: written as \
                     without",
                );
            }
            self.joints.push(Joint { row, points, open });
        }
        self.join();
    }

    /// Which nodes the closed switches make one.
    fn join(&mut self) {
        let mut sets = UnionFind::new(self.points.len());
        let mut unlike = 0;
        for j in self.joints.iter().filter(|j| !j.open) {
            let [a, b] = j.points.map(|p| self.buses[self.points[p].bus].kv);
            unlike += usize::from(a != b);
            sets.union(j.points[0], j.points[1]);
        }
        self.note_of(
            unlike,
            "closed switch(es) between buses of different nominal voltages, which are one node of \
             the first one's",
        );
        self.root = (0..self.points.len()).map(|p| sets.find(p)).collect();
        self.turns = Turns::new(self.points.len());
    }

    /// The bus that `column` names, by its place.
    pub fn bus_of(&self, row: Row, column: &str) -> Option<usize> {
        self.bus_at.get(row.refer(column)?.as_str()).copied()
    }

    /// The nodes of a branch at the buses that `columns` name. Notes one of
    /// `what` without a bus there.
    pub fn ends<const N: usize>(
        &mut self,
        row: Row,
        columns: [&str; N],
        table: &'static str,
        what: &str,
    ) -> Option<[usize; N]> {
        let found = columns.map(|c| self.bus_of(row, c));
        if found.contains(&None) {
            self.lose(row, &format!("{what} at a bus that is not there left out"));
            return None;
        }
        Some(found.map(|bus| {
            let bus = bus.expect("a bus");
            let behind = self.behind.get(&(table, row.index().to_string(), bus));
            behind.copied().unwrap_or(bus)
        }))
    }

    pub fn kv(&self, point: usize) -> f64 {
        self.buses[self.points[point].bus].kv
    }

    /// Whether the bus of a node is in service.
    pub fn bus_on(&self, point: usize) -> bool {
        self.buses[self.points[point].bus].on
    }

    pub fn place(&self, point: usize) -> &Place {
        &self.places[self.points[point].bus]
    }

    fn base_voltage(&mut self, kv: f64) -> String {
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

    /// The regions, substations and voltage levels, and which bus is where.
    fn containers(&mut self, stem: &str) {
        let whole = self.b.add("GeographicalRegion", "region", stem);
        self.region = self.b.add("SubGeographicalRegion", "area", stem);
        self.b
            .link(&self.region, "SubGeographicalRegion.Region", &whole);

        let n = self.buses.len();
        let mut sets = UnionFind::new(n);
        for j in &self.joints {
            let [a, b] = j.points.map(|p| self.points[p].bus);
            sets.union(a, b);
        }
        for (table, sides) in [
            ("trafo", &["hv_bus", "lv_bus"][..]),
            ("trafo3w", &["hv_bus", "mv_bus", "lv_bus"]),
        ] {
            for row in self.net.table(table).rows() {
                let at: Vec<usize> = sides.iter().filter_map(|s| self.bus_of(row, s)).collect();
                for w in at.windows(2) {
                    sets.union(w[0], w[1]);
                }
            }
        }
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for i in 0..n {
            groups.entry(sets.find(i)).or_default().push(i);
        }
        self.places = vec![Place::default(); n];
        for (first, members) in groups {
            // It is called after its first bus of the highest voltage.
            let highest = members.iter().map(|&i| self.buses[i].kv);
            let highest = highest.fold(0.0, f64::max);
            let main = members.iter().find(|&&i| self.buses[i].kv == highest);
            let main = *main.expect("a group has members");
            let name = station_name(&self.points[main].name).to_string();
            let index = self.buses[first].row.index();
            let substation = self
                .b
                .add("Substation", &format!("substation:{index}"), &name);
            self.b.link(&substation, "Substation.Region", &self.region);

            let mut levels: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for i in members {
                levels.entry(kv_text(self.buses[i].kv)).or_default().push(i);
            }
            for (text, of) in levels {
                let kv = self.buses[of[0]].kv;
                let bv = self.base_voltage(kv);
                let key = format!("level:{index}:{text}");
                let vl = self
                    .b
                    .add("VoltageLevel", &key, &format!("{name} {text} kV"));
                self.b.link(&vl, "VoltageLevel.Substation", &substation);
                self.b.link(&vl, "VoltageLevel.BaseVoltage", &bv);
                // The limits its buses share; where they differ, each has its own.
                let (high, low) = self.limits_of(of[0]);
                if of.iter().all(|&i| self.limits_of(i) == (high, low)) {
                    let own = [("highVoltageLimit", high), ("lowVoltageLimit", low)];
                    for (attr, kv) in own {
                        if let Some(kv) = kv {
                            self.b.num(&vl, &format!("VoltageLevel.{attr}"), kv);
                        }
                    }
                }
                for i in of {
                    self.places[i] = Place {
                        vl: vl.clone(),
                        bv: bv.clone(),
                        substation: substation.clone(),
                    };
                }
            }
        }
    }

    /// The highest and the lowest voltage of a bus, kV. pandapower's own of none
    /// are 2 and 0.
    fn limits_of(&self, bus: usize) -> grid::VoltageLimits {
        let of = &self.buses[bus];
        let high = of.row.positive("max_vm_pu").filter(|u| *u < 2.0);
        let low = of.row.positive("min_vm_pu");
        (high.map(|u| u * of.kv), low.map(|u| u * of.kv))
    }

    /// The nodes, busbars and switches.
    fn nodes(&mut self) {
        let busbar = |bus: &Bus| !matches!(bus.row.text("type"), Some("n" | "m"));
        // The busbar names a topological node, where it has one.
        let mut names: HashMap<usize, (bool, String)> = HashMap::new();
        for (p, bus) in self.buses.iter().enumerate() {
            let own = (busbar(bus), self.points[p].name.clone());
            let name = names.entry(self.root[p]).or_insert_with(|| own.clone());
            if own.0 && !name.0 {
                *name = own;
            }
        }
        let mut topological: HashMap<usize, String> = HashMap::new();
        for p in 0..self.points.len() {
            let place = self.place(p).clone();
            let root = self.root[p];
            let own = self.place(root).clone();
            let tn = topological.entry(root).or_insert_with(|| {
                let of = &self.points[root];
                let name = names.get(&root).map_or(&of.name, |(_, name)| name);
                let key = format!("{}:tnode", of.key);
                let b = &mut self.b;
                let id = b.add("TopologicalNode", &key, name);
                b.link(&id, "TopologicalNode.BaseVoltage", &own.bv);
                b.link(&id, "TopologicalNode.ConnectivityNodeContainer", &own.vl);
                id
            });
            let tn = tn.clone();
            let key = format!("{}:node", self.points[p].key);
            if let Some(bus) = self.buses.get(p) {
                let row = bus.row;
                self.call(&key, "ConnectivityNode", row);
            }
            let cn = self.b.add("ConnectivityNode", &key, &self.points[p].name);
            let b = &mut self.b;
            b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", &place.vl);
            b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);
            if let Some(bus) = self.buses.get(p) {
                let of = format!("bus {}", bus.row.index());
                b.text(&cn, "IdentifiedObject.description", &of);
            }
            self.nodes.push([cn, tn]);
        }

        for p in 0..self.buses.len() {
            let (row, on) = (self.buses[p].row, self.buses[p].on);
            let of = ("bus".to_string(), row.index().to_string());
            if !busbar(&self.buses[p]) {
                self.ids.insert(of, self.nodes[p][0].clone());
                continue;
            }
            let vl = self.place(p).vl.clone();
            let id = self.equipment(row, "BusbarSection", &vl, on);
            self.connect(&id, &format!("bus:{}", row.index()), 1, p, on);
        }

        for j in std::mem::take(&mut self.joints) {
            let class = match j.row.text("type") {
                Some("DS") => "Disconnector",
                Some("LBS" | "LS") => "LoadBreakSwitch",
                _ => "Breaker",
            };
            let vl = self.place(j.points[0]).vl.clone();
            let id = self.equipment(j.row, class, &vl, true);
            let b = &mut self.b;
            b.flag(&id, "Switch.normalOpen", j.open);
            b.flag(&id, "Switch.open", j.open);
            b.flag(&id, "Switch.locked", false);
            b.flag(&id, "Switch.retained", false);
            if let Some(ka) = j.row.positive("in_ka") {
                b.num(&id, "Switch.ratedCurrent", ka * 1e3);
            }
            self.sv.switches.push((id.clone(), j.open));
            let key = format!("switch:{}", j.row.index());
            for (k, &p) in j.points.iter().enumerate() {
                let on = self.bus_on(p);
                self.connect(&id, &key, k + 1, p, on);
            }
        }
    }

    /// The voltage limits of the buses that differ from others of their voltage
    /// level, once every node has a terminal.
    fn voltage_limits(&mut self) {
        let mut shared: HashMap<&str, Option<grid::VoltageLimits>> = HashMap::new();
        for i in 0..self.buses.len() {
            let limits = self.limits_of(i);
            let of = shared.entry(&self.places[i].vl).or_insert(Some(limits));
            if *of != Some(limits) {
                *of = None;
            }
        }
        let own = (0..self.buses.len()).filter(|&i| shared[self.places[i].vl.as_str()].is_none());
        let own: Vec<usize> = own.collect();
        let mut types = None;
        for i in own {
            let limits = self.limits_of(i);
            let Some(at) = self.standing.get(&self.root[i]).cloned() else {
                continue;
            };
            let b = &mut self.b;
            let types = types.get_or_insert_with(|| grid::voltage_limit_types(b));
            let (key, name) = (&self.points[i].key, &self.points[i].name);
            let key = format!("{key}:voltage limits");
            grid::voltage_limits(b, &key, &format!("{name} limits"), &at, types, limits);
        }
    }

    // --- What the equipment shares ---

    /// Gives what `key` will name the mRID that `row` has from a CGMES model it was
    /// read from, if that was of the same class.
    fn call(&mut self, key: &str, class: &str, row: Row) {
        if row.text("origin_class") != Some(class) {
            return;
        }
        let Some(mrid) = row.text("origin_id") else {
            return;
        };
        let mrid = mrid.trim_start_matches('#').trim_start_matches('_');
        if is_uuid(mrid) && self.called.insert(mrid.to_string()) {
            self.b.call(key, mrid);
        }
    }

    /// The equipment `row` becomes, of `class`, in `container`.
    pub fn equipment(&mut self, row: Row, class: &str, container: &str, on: bool) -> String {
        let (table, index) = (&row.table.name, row.index());
        let key = format!("{table}:{index}");
        self.call(&key, class, row);
        let id = self.part(&key, &row.name(), class, container, on);
        let mut text = format!("{} {index}", table.replace('_', " "));
        if let Some(typed) = row.text("std_type") {
            text = format!("{text}, {typed}");
        }
        self.b.text(&id, "IdentifiedObject.description", &text);
        self.ids
            .insert((table.clone(), index.to_string()), id.clone());
        id
    }

    /// Equipment that is only a part of a row, or added beside it.
    pub fn part(
        &mut self,
        key: &str,
        name: &str,
        class: &str,
        container: &str,
        on: bool,
    ) -> String {
        let id = self.b.add(class, key, name);
        // A line gets its container with its values.
        if !container.is_empty() {
            self.b.link(&id, "Equipment.EquipmentContainer", container);
        }
        self.b.flag(&id, "Equipment.inService", on);
        if class != "BusbarSection" && !class.ends_with("Unit") {
            self.sv.status.push((id.clone(), on));
        }
        id
    }

    /// Terminal `seq` of equipment `id`, at a node.
    pub fn connect(&mut self, id: &str, key: &str, seq: usize, point: usize, on: bool) -> String {
        let [cn, tn] = &self.nodes[point];
        let t = terminal(&mut self.b, id, key, seq, cn, tn, on);
        self.standing
            .entry(self.root[point])
            .or_insert_with(|| t.clone());
        t
    }

    /// A node inside equipment at `point`, such as a source's behind its
    /// impedance.
    pub fn inner(&mut self, key: &str, name: &str, point: usize) -> usize {
        let place = self.place(point).clone();
        let b = &mut self.b;
        let tn = b.add("TopologicalNode", &format!("{key}:tnode"), name);
        b.link(&tn, "TopologicalNode.BaseVoltage", &place.bv);
        b.link(&tn, "TopologicalNode.ConnectivityNodeContainer", &place.vl);
        let cn = b.add("ConnectivityNode", &format!("{key}:node"), name);
        b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", &place.vl);
        b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);
        let new = self.points.len();
        self.points.push(Point {
            bus: self.points[point].bus,
            key: key.to_string(),
            name: name.to_string(),
        });
        self.nodes.push([cn, tn]);
        self.root.push(new);
        self.turns.parent.push(new);
        self.turns.hours.push(0);
        new
    }

    /// Says that a branch in service joins two nodes, of which the second lags the
    /// first by `hours`. False where others already join them with other hours.
    pub fn joins(&mut self, a: usize, b: usize, hours: i64) -> bool {
        self.turns.join(self.root[a], self.root[b], hours)
    }

    /// The hours that `b` lags `a` by the branches that [`join`](Self::joins) them.
    pub fn lag(&self, a: usize, b: usize) -> Option<i64> {
        let ((ra, ha), (rb, hb)) = (self.turns.find(self.root[a]), self.turns.find(self.root[b]));
        (ra == rb).then(|| (hb - ha).rem_euclid(12))
    }

    /// The control holding the voltage at `point` at `kv`, one per topological
    /// node; `row` is what holds it.
    pub fn holds(&mut self, row: Row, point: usize, kv: f64) -> String {
        let root = self.root[point];
        if let Some((id, held)) = self.controls.get(&root) {
            let (id, held) = (id.clone(), *held);
            if (held - kv).abs() > 1e-6 * kv {
                self.lose(
                    row,
                    "machine(s) or external grid(s) hold a node's voltage together with another \
                     of a different set point: the first one's is used",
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

    /// The permanent limit of `amps` at `terminal`, number `k` of those of the
    /// equipment `key`. From 9,999 kA on it is none.
    pub fn limit(&mut self, (key, name): (&str, &str), k: usize, terminal: &str, amps: f64) {
        if !positive(amps) || amps >= 9.999e6 {
            return;
        }
        let b = &mut self.b;
        let kind = self
            .patl
            .get_or_insert_with(|| grid::limit_type(b, "PATL", None));
        let key = format!("{key}:limits{k}");
        let set = grid::limit_set(b, &key, &format!("{name} limits"), terminal);
        grid::current_limit(b, &format!("{key}:PATL"), "PATL", &set, kind, amps);
    }

    /// The least reactance a branch at `kv` gets.
    pub fn least_x(kv: f64) -> f64 {
        LEAST_X * kv * kv / 100.0
    }

    /// The results of `row`'s element, where the file has any.
    pub fn results(&self, row: Row) -> Option<Row<'a>> {
        if !self.net.converged {
            return None;
        }
        let results = self.net.table(&format!("res_{}", row.table.name));
        results.row(row.index())
    }

    // --- The state ---

    /// The buses' voltages, where the file has a load flow's.
    fn voltages(&mut self) {
        for p in 0..self.buses.len() {
            let Some(result) = self.results(self.buses[p].row) else {
                continue;
            };
            if let Some(vm) = result.positive("vm_pu") {
                let volts = (vm * self.buses[p].kv, result.or("va_degree", 0.0));
                self.volts.entry(self.root[p]).or_insert(volts);
            }
        }
    }

    /// Voltages and islands. An island is of nodes with a voltage: the others
    /// had none in the load flow either.
    fn state(&mut self) {
        let without = (0..self.points.len())
            .filter(|&p| self.root[p] == p && !self.volts.contains_key(&p))
            .count();
        self.note_of(
            without,
            "node(s) without a voltage in the results left out of the SV",
        );
        // pandapower leaves the turn of the vector groups out of the angles where it
        // is told to: the angles across the transformers show which.
        let mut turned = [0usize; 2];
        for (table, sides) in [
            ("trafo", &[("hv_bus", "lv_bus", "shift_degree")][..]),
            (
                "trafo3w",
                &[
                    ("hv_bus", "mv_bus", "shift_mv_degree"),
                    ("hv_bus", "lv_bus", "shift_lv_degree"),
                ],
            ),
        ] {
            for row in self.net.table(table).rows() {
                for (from, to, column) in sides {
                    let shift = row.or(column, 0.0);
                    let angle = |side: &str| {
                        let bus = self.bus_of(row, side)?;
                        Some(self.volts.get(&self.root[bus])?.1)
                    };
                    let on = row.flag("in_service") != Some(false);
                    if let (true, Some(a), Some(b)) = (on && shift != 0.0, angle(from), angle(to)) {
                        let apart = |v: f64| wrap(v).abs();
                        let as_shifted = apart(a - b - shift) < apart(a - b);
                        turned[usize::from(as_shifted)] += 1;
                    }
                }
            }
        }
        let turned = turned[1] > turned[0];

        let mut islands: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut roots: Vec<usize> = self.volts.keys().copied().collect();
        roots.sort_unstable();
        for r in roots {
            islands.entry(self.turns.find(r).0).or_default().push(r);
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
            if let Some(r) = marked {
                let tn = &self.nodes[*r][1];
                self.b
                    .link(&id, "TopologicalIsland.AngleRefTopologicalNode", tn);
            }
            // The file's angles have the turn of each transformer's vector group,
            // which a balanced load flow on a CGMES model leaves out.
            let start = self.turns.find(*marked.unwrap_or(&first)).1;
            for r in members {
                let (kv, mut degrees) = self.volts[&r];
                let hours = (self.turns.find(r).1 - start).rem_euclid(12);
                if turned && hours != 0 {
                    degrees = wrap(degrees + 30.0 * hours as f64);
                }
                let tn = self.nodes[r][1].clone();
                self.sv.voltage.push((tn, kv, degrees));
            }
        }
    }

    // --- What is left ---

    /// The records of what the file has and the model does not, with the notes on
    /// those that no other one is of.
    fn leftovers(&mut self) -> Vec<SourceRecord> {
        let mut records = Vec::new();
        let mut unread: Vec<String> = Vec::new();
        for (t, table) in self.net.tables.iter().enumerate() {
            let name = table.name.as_str();
            if table.is_empty() || name.starts_with("res_") || name.starts_with('_') {
                continue;
            }
            let read = READ.iter().find(|(of, _)| *of == name).map(|(_, c)| *c);
            if read.is_none() {
                if REFERRED.contains(&name) {
                    continue;
                }
                unread.push(format!("{} {name}", table.len()));
            }
            let read = read.unwrap_or_default();
            let (mut columns, mut count) = (BTreeSet::new(), 0);
            for row in table.rows() {
                let whole = self.lost.contains(&(t, row.at));
                let kept = self.kept.get(&(t, row.at)).map_or(&[][..], |c| &c[..]);
                let fields = row.fields(|column, v| {
                    let told = read.contains(&column) || usual(name, column, v);
                    whole || kept.contains(&column) || !told
                });
                if fields.is_empty() {
                    continue;
                }
                // What is kept has a note of its own.
                let others = fields.iter().map(|(name, _)| name);
                let mut others = others.filter(|c| !kept.contains(&c.as_str())).peekable();
                if !whole && !read.is_empty() && others.peek().is_some() {
                    count += 1;
                    columns.extend(others.cloned());
                }
                let record = SourceRecord::new(name, row.index(), fields);
                records.push(record.at(self.objects_of(row)));
            }
            let columns = columns.into_iter().collect::<Vec<_>>().join(", ");
            let text = format!("row(s) of {name} have what the model does not: {columns}");
            self.note_of(count, &text);
        }
        if !unread.is_empty() {
            let text = format!(
                "table(s) not converted, rows of each: {}",
                unread.join(", ")
            );
            self.note_of(unread.len(), &text);
        }
        records
    }

    /// The objects `row` became, or those of what it is about, such as a cost's
    /// generator.
    fn objects_of(&self, row: Row) -> Vec<String> {
        let id = |table: &str, index: &str| {
            let key = (table.to_string(), index.to_string());
            self.ids.get(&key).cloned()
        };
        if let Some(own) = id(&row.table.name, row.index()) {
            return vec![own];
        }
        let kind = row.text("et").or(row.text("element_type"));
        let of = kind.zip(row.refer("element"));
        let of = of.and_then(|(table, index)| id(table, &index));
        of.into_iter().collect()
    }
}

/// `degrees` between -180 and 180.
pub(super) fn wrap(degrees: f64) -> f64 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

pub fn convert(net: &Network, stem: &str, options: &Options) -> Result<Model, PandapowerError> {
    if net.table("bus").is_empty() {
        return Err(PandapowerError::Unsupported(
            "the network has no bus, so no grid".into(),
        ));
    }
    let mut map = Map::new(net, stem);
    map.topology();
    map.containers(stem);
    map.nodes();
    map.voltages();
    map.lines();
    map.impedances();
    map.transformers();
    map.injections();
    map.compensators();
    map.series_capacitors();
    map.direct_current();
    map.places();
    map.voltage_limits();

    let mut codes = vec!["EQ", "SSH", "TP"];
    if map.volts.is_empty() {
        map.notes.push((
            "the file has no results of a load flow: no SV is written".into(),
            0,
        ));
    } else {
        map.state();
        let sv = std::mem::take(&mut map.sv);
        sv.write(&mut map.b);
        codes.push("SV");
    }
    if map.short_circuit {
        codes.push("SC");
        let unsaid = map.unsaid;
        map.note_of(
            unsaid,
            "branch(es) without all of their zero sequence in the file, which a validation misses",
        );
    }
    if map.placed {
        codes.push("GL");
    }
    if map.by_phase {
        codes.push(cimmodel::phases::CODE);
    }
    if map.references.is_empty() {
        map.notes.push((
            "nothing in service sets the angle: no external grid, and no generator marked slack"
                .into(),
            0,
        ));
    }

    let mut source = SourceData::of("pandapower");
    source.values = vec![
        (
            "format_version".into(),
            Value::Text(net.format_version.clone()),
        ),
        ("sn_mva".into(), Value::Number(net.base_mva)),
        ("f_hz".into(), Value::Number(net.frequency)),
    ];
    source.records = map.leftovers();
    if !net.others.is_empty() {
        let text = format!(
            "entries that are no table left out: {}",
            net.others.join(", ")
        );
        map.note_of(net.others.len(), &text);
    }
    let notes = std::mem::take(&mut map.notes);
    let notes = notes.into_iter().map(|(text, n)| match n {
        0 => text,
        n => format!("{n} {text}"),
    });
    let notes = notes.collect();
    let description = format!("Converted from the pandapower network {stem} by cimoxide-import");
    let header = Header::new("pandapower", description, options);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_add_up_and_contradictions_show() {
        let mut t = Turns::new(4);
        assert!(t.join(2, 3, 5));
        assert!(t.join(0, 1, 11));
        assert!(t.join(1, 2, 2));
        // 0 to 1 to 2 to 3: 11 + 2 + 5.
        assert_eq!(t.find(3), (0, 6));
        assert!(t.join(3, 0, 6));
        assert!(!t.join(0, 3, 0));
    }
}
