//! Bus-branch building blocks the converters share: a bus as a busbar with
//! its nodes, terminals, breakers at branch ends, current limits, generator
//! kinds and the SV.
//!
//! Each block adds its objects through [`Builder`] in a fixed order, so a
//! converter calling them in its source's order writes the same files every
//! time.

use std::collections::{BTreeMap, HashMap, HashSet};

use cimmodel::registry::type_registry;

use crate::build::Builder;

/// A union-find over `0..n`, for grouping buses into substations and islands.
pub struct UnionFind(Vec<usize>);

impl UnionFind {
    pub fn new(n: usize) -> Self {
        Self((0..n).collect())
    }

    pub fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    /// Joins the sets of `a` and `b`, the lower root winning, so a set's root
    /// is its first bus in file order. Returns whether they were apart.
    pub fn union(&mut self, a: usize, b: usize) -> bool {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return false;
        }
        let (keep, gone) = if ra < rb { (ra, rb) } else { (rb, ra) };
        self.0[gone] = keep;
        true
    }
}

/// From here on, in MW or Mvar, a limit is none.
pub const UNLIMITED: f64 = 9999.0;

/// Above zero, and so not NaN.
pub fn positive(v: f64) -> bool {
    v > 0.0
}

/// `230` for 230 kV, `13.8` for 13.8: how a base voltage reads in a key or a
/// name.
pub fn kv_text(kv: f64) -> String {
    kv.to_string()
}

/// `MASON CITY` for `MASON CITY 3`, `Olive` for `Olive V2`: a name without a
/// trailing section or voltage-level number. A name that is nothing but that
/// number stays whole.
pub fn station_name(name: &str) -> &str {
    let name = name.trim();
    let Some((rest, last)) = name.rsplit_once(char::is_whitespace) else {
        return name;
    };
    let digits = last
        .strip_prefix(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(last);
    if !rest.trim().is_empty() && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        rest.trim_end()
    } else {
        name
    }
}

/// A numbered bus of the source, as [`Layout::build`] places it.
pub struct Bus {
    pub number: u64,
    pub name: String,
    /// The source's own number of the bus, which a named bus otherwise loses.
    pub description: String,
    /// Base voltage, above zero.
    pub kv: f64,
    pub area: i64,
    /// Highest and lowest voltage, kV.
    pub limits: VoltageLimits,
}

/// The buses of a model in their substations and voltage levels.
pub struct Layout {
    /// Each bus's `ConnectivityNode`.
    pub node: Vec<String>,
    /// Each bus's `TopologicalNode`.
    pub tnode: Vec<String>,
    /// The terminal of each bus's busbar.
    pub busbar_terminal: Vec<String>,
    /// The voltage levels whose buses differ in their limits, and the buses in
    /// them, which have `VoltageLimit`s of their own.
    pub own_limits: (usize, Vec<usize>),
    bv: Vec<String>,
    vl: Vec<String>,
    substation: Vec<String>,
    area: Vec<String>,
}

impl Layout {
    /// The regions, base voltages, substations, voltage levels and busbars of
    /// `buses`. `group` has the first bus of each bus's substation, and
    /// `station` the name of the substation whose first bus it is given.
    /// `area_name` names an area by its number.
    pub fn build(
        b: &mut Builder,
        region_name: &str,
        buses: &[Bus],
        group: &[usize],
        station: impl Fn(usize) -> String,
        area_name: impl Fn(i64) -> String,
    ) -> Self {
        let n = buses.len();
        let region = b.add("GeographicalRegion", "region", region_name);
        let mut areas: BTreeMap<i64, String> = BTreeMap::new();
        for bus in buses {
            areas.entry(bus.area).or_insert_with(|| {
                let id = b.add(
                    "SubGeographicalRegion",
                    &format!("area:{}", bus.area),
                    &area_name(bus.area),
                );
                b.link(&id, "SubGeographicalRegion.Region", &region);
                id
            });
        }

        let mut base_voltage: BTreeMap<String, String> = BTreeMap::new();
        for bus in buses {
            let text = kv_text(bus.kv);
            base_voltage.entry(text.clone()).or_insert_with(|| {
                let id = b.add("BaseVoltage", &format!("bv:{text}"), &format!("{text} kV"));
                b.num(&id, "BaseVoltage.nominalVoltage", bus.kv);
                id
            });
        }
        let bv = |i: usize| base_voltage[&kv_text(buses[i].kv)].clone();

        let mut substation: HashMap<usize, String> = HashMap::new();
        for i in (0..n).filter(|&i| group[i] == i) {
            let id = b.add(
                "Substation",
                &format!("substation:{}", buses[i].number),
                &station(i),
            );
            b.link(&id, "Substation.Region", &areas[&buses[i].area]);
            substation.insert(i, id);
        }

        // One voltage level per substation and base voltage. It holds the voltage
        // limits its buses share; where they differ, each bus gets its own below.
        // `None` for a level whose buses differ.
        let mut limits: HashMap<(usize, String), Option<VoltageLimits>> = HashMap::new();
        for i in 0..n {
            let shared = limits
                .entry((group[i], kv_text(buses[i].kv)))
                .or_insert(Some(buses[i].limits));
            if *shared != Some(buses[i].limits) {
                *shared = None;
            }
        }
        let mut level: HashMap<(usize, String), String> = HashMap::new();
        for i in 0..n {
            let key = (group[i], kv_text(buses[i].kv));
            if level.contains_key(&key) {
                continue;
            }
            let id = b.add(
                "VoltageLevel",
                &format!("level:{}:{}", buses[group[i]].number, key.1),
                &format!("{} {} kV", station(group[i]), key.1),
            );
            b.link(&id, "VoltageLevel.Substation", &substation[&group[i]]);
            b.link(&id, "VoltageLevel.BaseVoltage", &bv(i));
            let (high, low) = limits[&key].unwrap_or_default();
            if let Some(high) = high {
                b.num(&id, "VoltageLevel.highVoltageLimit", high);
            }
            if let Some(low) = low {
                b.num(&id, "VoltageLevel.lowVoltageLimit", low);
            }
            level.insert(key, id);
        }
        let vl = |i: usize| level[&(group[i], kv_text(buses[i].kv))].clone();

        // Buses as busbars, nodes and topological nodes.
        let mut layout = Self {
            node: Vec::with_capacity(n),
            tnode: Vec::with_capacity(n),
            busbar_terminal: Vec::with_capacity(n),
            own_limits: (0, Vec::new()),
            bv: (0..n).map(bv).collect(),
            vl: (0..n).map(vl).collect(),
            substation: group.iter().map(|g| substation[g].clone()).collect(),
            area: buses.iter().map(|b| areas[&b.area].clone()).collect(),
        };
        for (i, of) in buses.iter().enumerate() {
            let key = format!("bus:{}", of.number);
            let (cn, tn, t) = bus(
                b,
                &key,
                &of.name,
                Some(&of.description),
                &layout.vl[i],
                &layout.bv[i],
            );
            layout.node.push(cn);
            layout.tnode.push(tn);
            layout.busbar_terminal.push(t);
        }

        let own: Vec<usize> = (0..n)
            .filter(|&i| limits[&(group[i], kv_text(buses[i].kv))].is_none())
            .collect();
        if !own.is_empty() {
            let types = voltage_limit_types(b);
            for &i in &own {
                voltage_limits(
                    b,
                    &format!("bus:{}:limits", buses[i].number),
                    &format!("{} limits", buses[i].name),
                    &layout.busbar_terminal[i],
                    &types,
                    buses[i].limits,
                );
            }
        }
        layout.own_limits = (limits.values().filter(|l| l.is_none()).count(), own);
        layout
    }

    /// The `BaseVoltage` of bus `i`.
    pub fn bv(&self, i: usize) -> &str {
        &self.bv[i]
    }

    /// The `VoltageLevel` of bus `i`.
    pub fn vl(&self, i: usize) -> &str {
        &self.vl[i]
    }

    /// The `Substation` of bus `i`.
    pub fn substation(&self, i: usize) -> &str {
        &self.substation[i]
    }

    /// The `SubGeographicalRegion` of bus `i`.
    pub fn area(&self, i: usize) -> &str {
        &self.area[i]
    }
}

/// A bus: its `ConnectivityNode`, its `TopologicalNode` and a `BusbarSection`
/// on them, in voltage level `vl` at base voltage `bv`. Returns the node, the
/// topological node and the busbar's terminal.
pub fn bus(
    b: &mut Builder,
    key: &str,
    name: &str,
    description: Option<&str>,
    vl: &str,
    bv: &str,
) -> (String, String, String) {
    let cn = b.add("ConnectivityNode", &format!("{key}:node"), name);
    if let Some(d) = description {
        b.text(&cn, "IdentifiedObject.description", d);
    }
    b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", vl);
    let tn = b.add("TopologicalNode", &format!("{key}:tnode"), name);
    if let Some(d) = description {
        b.text(&tn, "IdentifiedObject.description", d);
    }
    b.link(&tn, "TopologicalNode.BaseVoltage", bv);
    b.link(&tn, "TopologicalNode.ConnectivityNodeContainer", vl);
    b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);
    let bbs = b.add("BusbarSection", key, name);
    b.link(&bbs, "Equipment.EquipmentContainer", vl);
    b.flag(&bbs, "Equipment.inService", true);
    let t = terminal(b, &bbs, key, 1, &cn, &tn, true);
    (cn, tn, t)
}

/// A terminal of `equipment`, at node `cn` and topological node `tn`.
pub fn terminal(
    b: &mut Builder,
    equipment: &str,
    key: &str,
    seq: usize,
    cn: &str,
    tn: &str,
    connected: bool,
) -> String {
    let name = format!(
        "{} T{seq}",
        b.ds.entries[equipment]
            .get_str("IdentifiedObject.name")
            .unwrap_or_default()
    );
    let t = b.add("Terminal", &format!("{key}:t{seq}"), &name);
    b.link(&t, "Terminal.ConductingEquipment", equipment);
    b.link(&t, "Terminal.ConnectivityNode", cn);
    b.link(&t, "Terminal.TopologicalNode", tn);
    b.int(&t, "ACDCTerminal.sequenceNumber", seq as i64);
    b.value(&t, "Terminal.phases", "PhaseCode.ABC");
    b.flag(&t, "ACDCTerminal.connected", connected);
    t
}

/// One end of a branch, as [`branch_end`] builds it.
pub struct End<'a> {
    /// The branch's key and name.
    pub key: &'a str,
    pub name: &'a str,
    /// How the bus at this end reads in a name (`14`, `BBE1AA11`).
    pub bus: &'a str,
    /// 1 or 2.
    pub side: usize,
    /// Whether the branch is out of service, its breakers open.
    pub out: bool,
    /// The bus's node and topological node.
    pub node: &'a str,
    pub tnode: &'a str,
    /// The bus's voltage level and base voltage.
    pub vl: &'a str,
    pub bv: &'a str,
}

/// The breaker at one end of a branch, between the bus's node and a node of
/// the branch's own, and that node with its topological node: the bus's while
/// the breaker is closed, one of its own while it is open.
pub fn branch_end(b: &mut Builder, end: &End, sv: &mut SvState) -> (String, String) {
    let side = end.side;
    let key = format!("{}:breaker{side}", end.key);
    let breaker = b.add("Breaker", &key, &format!("{} CB {}", end.name, end.bus));
    b.link(&breaker, "Equipment.EquipmentContainer", end.vl);
    b.flag(&breaker, "Equipment.inService", true);
    sv.switches.push((breaker.clone(), end.out));
    b.flag(&breaker, "Switch.normalOpen", end.out);
    b.flag(&breaker, "Switch.open", end.out);
    b.flag(&breaker, "Switch.locked", false);
    b.flag(&breaker, "Switch.retained", false);
    let cn = b.add(
        "ConnectivityNode",
        &format!("{}:node{side}", end.key),
        &format!("{} end {}", end.name, end.bus),
    );
    b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", end.vl);
    let tn = if end.out {
        let tn = b.add(
            "TopologicalNode",
            &format!("{}:tnode{side}", end.key),
            &format!("{} end {}", end.name, end.bus),
        );
        b.link(&tn, "TopologicalNode.BaseVoltage", end.bv);
        b.link(&tn, "TopologicalNode.ConnectivityNodeContainer", end.vl);
        tn
    } else {
        end.tnode.to_string()
    };
    b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);
    terminal(b, &breaker, &key, 1, end.node, end.tnode, true);
    terminal(b, &breaker, &key, 2, &cn, &tn, true);
    (cn, tn)
}

/// The series and shunt values of a branch or a transformer end, in ohms and
/// siemens.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Impedance {
    pub r: f64,
    pub x: f64,
    pub g: f64,
    pub b: f64,
}

/// The class of a branch that is no transformer. CGMES has no negative
/// impedances on lines: without shunt admittance a negative resistance makes an
/// equivalent, and a negative reactance a series capacitor.
pub fn branch_class(z: &Impedance) -> &'static str {
    if z.g != 0.0 || z.b != 0.0 {
        "ACLineSegment"
    } else if z.r < 0.0 {
        "EquivalentBranch"
    } else if z.x < 0.0 {
        "SeriesCompensator"
    } else {
        "ACLineSegment"
    }
}

/// The values of the branch `id` of [`branch_class`], its base voltage `bv`,
/// and a `Line` of its own in `region` to hold it. `km` is a line's length, 0
/// where the source has none.
pub fn branch_values(
    b: &mut Builder,
    id: &str,
    (key, name): (&str, &str),
    z: &Impedance,
    km: f64,
    bv: &str,
    region: &str,
) {
    b.link(id, "ConductingEquipment.BaseVoltage", bv);
    let class = branch_class(z);
    b.num(id, &format!("{class}.r"), z.r);
    b.num(id, &format!("{class}.x"), z.x);
    if class == "ACLineSegment" {
        b.num(id, "ACLineSegment.bch", z.b);
        b.num(id, "ACLineSegment.gch", z.g);
        b.num(id, "Conductor.length", km);
    }
    let line = b.add("Line", &format!("{key}:line"), name);
    b.link(&line, "Line.Region", region);
    b.link(id, "Equipment.EquipmentContainer", &line);
}

/// How a winding is connected where the source does not say.
pub const STAR: (&str, i64) = ("Y", 0);

/// A winding of the transformer `of`, its end `n`, rated `u` kV, with how it is
/// connected (`Y`, `Yn`, `D`) and its phase angle clock.
#[allow(clippy::too_many_arguments)]
pub fn transformer_end(
    b: &mut Builder,
    (key, name): (&str, &str),
    of: &str,
    n: usize,
    terminal: &str,
    bv: &str,
    u: f64,
    connection: (&str, i64),
) -> String {
    let id = b.add(
        "PowerTransformerEnd",
        &format!("{key}:end{n}"),
        &format!("{name} {n}"),
    );
    b.link(&id, "PowerTransformerEnd.PowerTransformer", of);
    b.link(&id, "TransformerEnd.Terminal", terminal);
    b.link(&id, "TransformerEnd.BaseVoltage", bv);
    b.int(&id, "TransformerEnd.endNumber", n as i64);
    b.num(&id, "PowerTransformerEnd.ratedU", u);
    let (kind, clock) = connection;
    b.value(
        &id,
        "PowerTransformerEnd.connectionKind",
        &format!("WindingConnection.{kind}"),
    );
    b.int(&id, "PowerTransformerEnd.phaseAngleClock", clock);
    id
}

/// The impedance of a transformer end.
pub fn end_values(b: &mut Builder, end: &str, z: &Impedance) {
    b.num(end, "PowerTransformerEnd.r", z.r);
    b.num(end, "PowerTransformerEnd.x", z.x);
    b.num(end, "PowerTransformerEnd.b", z.b);
    b.num(end, "PowerTransformerEnd.g", z.g);
}

/// The steps of a tap changer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    pub low: i64,
    pub high: i64,
    pub neutral: i64,
    pub at: i64,
}

/// A `PhaseTapChangerLinear` on `end`, whose neutral voltage is `u` kV and
/// whose reactance is `x` at every step: the shift moves none. `on_load` where
/// it has a control, `controlled` where that is switched on.
#[allow(clippy::too_many_arguments)]
pub fn phase_changer(
    b: &mut Builder,
    (key, name): (&str, &str),
    end: &str,
    u: f64,
    x: f64,
    steps: Steps,
    degrees: f64,
    on_load: bool,
    controlled: bool,
    sv: &mut SvState,
) -> String {
    let id = b.add("PhaseTapChangerLinear", &format!("{key}:shift"), name);
    b.link(&id, "PhaseTapChanger.TransformerEnd", end);
    tap_steps(b, &id, u, steps);
    b.flag(&id, "TapChanger.ltcFlag", on_load);
    b.num(
        &id,
        "PhaseTapChangerLinear.stepPhaseShiftIncrement",
        degrees,
    );
    b.num(&id, "PhaseTapChangerLinear.xMin", x);
    b.num(&id, "PhaseTapChangerLinear.xMax", x);
    b.num(&id, "TapChanger.step", steps.at as f64);
    b.flag(&id, "TapChanger.controlEnabled", controlled);
    sv.taps.push((id.clone(), steps.at));
    id
}

/// A `PhaseTapChangerTabular` on `end`, with the angles and impedances of the
/// `PhaseTapChangerTable` `table`; the rest as for [`phase_changer`].
#[allow(clippy::too_many_arguments)]
pub fn phase_table(
    b: &mut Builder,
    (key, name): (&str, &str),
    end: &str,
    u: f64,
    steps: Steps,
    table: &str,
    on_load: bool,
    controlled: bool,
    sv: &mut SvState,
) -> String {
    let id = b.add("PhaseTapChangerTabular", &format!("{key}:shift"), name);
    b.link(&id, "PhaseTapChanger.TransformerEnd", end);
    tap_steps(b, &id, u, steps);
    b.flag(&id, "TapChanger.ltcFlag", on_load);
    b.link(&id, "PhaseTapChangerTabular.PhaseTapChangerTable", table);
    b.num(&id, "TapChanger.step", steps.at as f64);
    b.flag(&id, "TapChanger.controlEnabled", controlled);
    sv.taps.push((id.clone(), steps.at));
    id
}

/// A `RatioTapChanger` on `end`, whose voltage is `u` kV at the neutral step
/// and changes by `percent` of that with each step. `on_load` where it moves
/// under load.
#[allow(clippy::too_many_arguments)]
pub fn ratio_changer(
    b: &mut Builder,
    (key, name): (&str, &str),
    end: &str,
    u: f64,
    steps: Steps,
    percent: f64,
    on_load: bool,
    controlled: bool,
    sv: &mut SvState,
) -> String {
    let id = b.add("RatioTapChanger", &format!("{key}:tap"), name);
    b.link(&id, "RatioTapChanger.TransformerEnd", end);
    tap_steps(b, &id, u, steps);
    b.flag(&id, "TapChanger.ltcFlag", on_load);
    b.num(&id, "RatioTapChanger.stepVoltageIncrement", percent);
    b.num(&id, "TapChanger.step", steps.at as f64);
    b.flag(&id, "TapChanger.controlEnabled", controlled);
    sv.taps.push((id.clone(), steps.at));
    id
}

fn tap_steps(b: &mut Builder, id: &str, u: f64, steps: Steps) {
    b.int(id, "TapChanger.lowStep", steps.low);
    b.int(id, "TapChanger.highStep", steps.high);
    b.int(id, "TapChanger.neutralStep", steps.neutral);
    b.int(id, "TapChanger.normalStep", steps.at);
    b.num(id, "TapChanger.neutralU", u);
}

/// A deviation as `TapChangerTablePoint`s have it: percent, without the rounding
/// that would keep a step like the present one from having none.
pub fn percent(factor: f64) -> f64 {
    ((factor - 1.0) * 1e11).round() / 1e9
}

/// What a step of a tap changer's table does: its ratio, its angle in degrees,
/// and the percent by which it changes r, x, g and b.
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub ratio: f64,
    pub angle: f64,
    pub change: [f64; 4],
}

/// The table of a phase tap changer (`shifts`) or a ratio one, whose `points`
/// begin at step `low`.
pub fn tap_table(
    b: &mut Builder,
    (key, name): (&str, &str),
    shifts: bool,
    low: i64,
    points: impl IntoIterator<Item = Point>,
) -> String {
    let class = if shifts {
        "PhaseTapChangerTable"
    } else {
        "RatioTapChangerTable"
    };
    let table = b.add(class, key, name);
    for (step, point) in (low..).zip(points) {
        let id = b.add(&format!("{class}Point"), &format!("{key}:{step}"), "");
        b.link(&id, &format!("{class}Point.{class}"), &table);
        b.int(&id, "TapChangerTablePoint.step", step);
        b.num(&id, "TapChangerTablePoint.ratio", point.ratio);
        if shifts {
            b.num(&id, "PhaseTapChangerTablePoint.angle", point.angle);
        }
        for (attr, change) in ["r", "x", "g", "b"].into_iter().zip(point.change) {
            b.num(&id, &format!("TapChangerTablePoint.{attr}"), change);
        }
    }
    table
}

/// One step either way of `degrees`, set at `degrees`: a range whose largest
/// angle is the shift's own, which a reader scaling the reactance by the angle
/// (as gridoxide does between xMin and xMax) then leaves at its end's.
pub fn fixed_shift(degrees: f64) -> (Steps, f64) {
    let steps = Steps {
        low: -1,
        high: 1,
        neutral: 0,
        at: degrees.signum() as i64,
    };
    (steps, degrees.abs())
}

/// The current limits at `terminal`, end `k` of the branch, from apparent
/// powers at `kv`: the first of `rates` permanent, the others for a time, each
/// only where it is above the one before it.
pub fn ratings(
    b: &mut Builder,
    (key, name): (&str, &str),
    k: usize,
    terminal: &str,
    kv: f64,
    rates: [(f64, Option<&String>, &str); 3],
) {
    let mut set: Option<String> = None;
    let mut below = 0.0f64;
    for (mva, kind, label) in rates {
        let Some(kind) = kind else { continue };
        if !positive(mva) || mva <= below {
            continue;
        }
        below = mva;
        let set = set
            .get_or_insert_with(|| {
                limit_set(
                    b,
                    &format!("{key}:limits{k}"),
                    &format!("{name} limits"),
                    terminal,
                )
            })
            .clone();
        let amps = mva * 1e3 / (3f64.sqrt() * kv);
        let key = format!("{key}:limits{k}:{label}");
        current_limit(b, &key, label, &set, kind, amps);
    }
}

/// An operational limit type: the permanent limit, or a temporary one of
/// `duration` seconds.
pub fn limit_type(b: &mut Builder, name: &str, duration: Option<f64>) -> String {
    let id = b.add("OperationalLimitType", &format!("limit type:{name}"), name);
    match duration {
        None => {
            b.value(&id, "OperationalLimitType.kind", "LimitKind.patl");
            b.flag(&id, "OperationalLimitType.isInfiniteDuration", true);
        }
        Some(seconds) => {
            b.value(&id, "OperationalLimitType.kind", "LimitKind.tatl");
            b.flag(&id, "OperationalLimitType.isInfiniteDuration", false);
            b.num(&id, "OperationalLimitType.acceptableDuration", seconds);
        }
    }
    b.value(
        &id,
        "OperationalLimitType.direction",
        "OperationalLimitDirectionKind.absoluteValue",
    );
    id
}

/// The limit set of `terminal`, keyed `key`.
pub fn limit_set(b: &mut Builder, key: &str, name: &str, terminal: &str) -> String {
    let id = b.add("OperationalLimitSet", key, name);
    b.link(&id, "OperationalLimitSet.Terminal", terminal);
    id
}

/// A current limit of `amps` in `set`, of limit type `kind`.
pub fn current_limit(b: &mut Builder, key: &str, label: &str, set: &str, kind: &str, amps: f64) {
    let limit = b.add("CurrentLimit", key, label);
    b.link(&limit, "OperationalLimit.OperationalLimitSet", set);
    b.link(&limit, "OperationalLimit.OperationalLimitType", kind);
    b.num(&limit, "CurrentLimit.normalValue", amps);
    b.num(&limit, "CurrentLimit.value", amps);
}

/// A bus's highest and lowest voltage, in kV, where it has them.
pub type VoltageLimits = (Option<f64>, Option<f64>);

/// The limit types of a highest and a lowest voltage, both held for good.
pub fn voltage_limit_types(b: &mut Builder) -> [String; 2] {
    [("High voltage", "high"), ("Low voltage", "low")].map(|(name, side)| {
        let id = b.add("OperationalLimitType", &format!("limit type:{name}"), name);
        b.value(
            &id,
            "OperationalLimitType.kind",
            &format!("LimitKind.{side}Voltage"),
        );
        b.flag(&id, "OperationalLimitType.isInfiniteDuration", true);
        b.value(
            &id,
            "OperationalLimitType.direction",
            &format!("OperationalLimitDirectionKind.{side}"),
        );
        id
    })
}

/// The voltage limits of the bus at `terminal`, in a set keyed `key`, of the
/// [`voltage_limit_types`]. A bus without either gets no set.
pub fn voltage_limits(
    b: &mut Builder,
    key: &str,
    name: &str,
    terminal: &str,
    types: &[String; 2],
    (high, low): VoltageLimits,
) {
    if high.is_none() && low.is_none() {
        return;
    }
    let set = limit_set(b, key, name, terminal);
    let sides = [("High voltage", high), ("Low voltage", low)];
    for ((label, kv), kind) in sides.into_iter().zip(types) {
        let Some(kv) = kv else { continue };
        let limit = b.add("VoltageLimit", &format!("{key}:{label}"), label);
        b.link(&limit, "OperationalLimit.OperationalLimitSet", &set);
        b.link(&limit, "OperationalLimit.OperationalLimitType", kind);
        b.num(&limit, "VoltageLimit.normalValue", kv);
        b.num(&limit, "VoltageLimit.value", kv);
    }
}

/// What a machine is, by the range of its output (`pmin`, `pmax`, positive
/// producing), as CGMES ties the two together, and what it does now, by its
/// output `p`: its `SynchronousMachineKind` and `SynchronousMachineOperatingMode`.
fn machine_kind([pmin, pmax]: [f64; 2], p: f64) -> (&'static str, &'static str) {
    match (pmin < 0.0, pmax > 0.0) {
        (false, true) => ("generator", "generator"),
        (true, true) if p < 0.0 => ("generatorOrMotor", "motor"),
        (true, true) => ("generatorOrMotor", "generator"),
        (true, false) => ("motor", "motor"),
        (false, false) => ("condenser", "condenser"),
    }
}

/// A synchronous machine and what drives it. Power is positive producing, in
/// MW and Mvar.
pub struct Machine<'a> {
    /// The class of its `GeneratingUnit`.
    pub unit: &'a str,
    /// Where the unit is.
    pub substation: &'a str,
    pub in_service: bool,
    /// Lowest and highest active power.
    pub p_range: [f64; 2],
    pub p: f64,
    /// Lowest and highest reactive power.
    pub q_range: [f64; 2],
    pub q: f64,
    /// MVA and kV.
    pub rated: [f64; 2],
    /// Whether it takes the imbalance of its grid.
    pub reference: bool,
}

/// The unit of the `SynchronousMachine` `id`, whose key and name are given, and
/// the values of both. Returns the unit.
pub fn machine_values(b: &mut Builder, id: &str, (key, name): (&str, &str), m: &Machine) -> String {
    let unit = b.add(m.unit, &format!("{key}:unit"), name);
    b.link(&unit, "Equipment.EquipmentContainer", m.substation);
    b.flag(&unit, "Equipment.inService", m.in_service);
    // Both are required, and no source says them but by what the machine takes.
    match m.unit {
        "HydroGeneratingUnit" => b.value(
            &unit,
            "HydroGeneratingUnit.energyConversionCapability",
            match m.p_range[0] < 0.0 && m.p_range[1] > 0.0 {
                true => "HydroEnergyConversionKind.pumpAndGenerator",
                false => "HydroEnergyConversionKind.generator",
            },
        ),
        "WindGeneratingUnit" => b.value(
            &unit,
            "WindGeneratingUnit.windGenUnitType",
            "WindGenUnitKind.onshore",
        ),
        _ => {}
    }
    b.num(&unit, "GeneratingUnit.minOperatingP", m.p_range[0]);
    b.num(&unit, "GeneratingUnit.maxOperatingP", m.p_range[1]);
    let share = if m.reference { 1.0 } else { 0.0 };
    b.num(&unit, "GeneratingUnit.normalPF", share);

    b.link(id, "RotatingMachine.GeneratingUnit", &unit);
    b.num(id, "RotatingMachine.ratedS", m.rated[0]);
    b.num(id, "RotatingMachine.ratedU", m.rated[1]);
    b.num(id, "SynchronousMachine.minQ", m.q_range[0]);
    b.num(id, "SynchronousMachine.maxQ", m.q_range[1]);
    let (kind, mode) = machine_kind(m.p_range, m.p);
    let kind = format!("SynchronousMachineKind.{kind}");
    b.value(id, "SynchronousMachine.type", &kind);
    let mode = format!("SynchronousMachineOperatingMode.{mode}");
    b.value(id, "SynchronousMachine.operatingMode", &mode);
    // Load sign: a machine producing has negative p and q.
    b.num(id, "RotatingMachine.p", -m.p);
    b.num(id, "RotatingMachine.q", -m.q);
    let priority = i64::from(m.reference);
    b.int(id, "SynchronousMachine.referencePriority", priority);
    unit
}

/// What every `ExternalNetworkInjection` has. `p` and `q` are what it takes.
pub fn injection_values(b: &mut Builder, id: &str, (p, q): (f64, f64), bias: f64, reference: bool) {
    for (attr, value) in [
        ("p", p),
        ("q", q),
        ("minP", -UNLIMITED),
        ("maxP", UNLIMITED),
        ("minQ", -UNLIMITED),
        ("maxQ", UNLIMITED),
        ("governorSCD", bias),
    ] {
        b.num(id, &format!("ExternalNetworkInjection.{attr}"), value);
    }
    b.int(
        id,
        "ExternalNetworkInjection.referencePriority",
        i64::from(reference),
    );
}

/// A capability curve of `class`: at each active power, the lowest and the
/// highest reactive power.
pub fn capability_curve(
    b: &mut Builder,
    class: &str,
    key: &str,
    name: &str,
    points: impl IntoIterator<Item = [f64; 3]>,
) -> String {
    let curve = b.add(class, key, name);
    b.value(&curve, "Curve.curveStyle", "CurveStyle.straightLineYValues");
    b.value(&curve, "Curve.xUnit", "UnitSymbol.W");
    b.value(&curve, "Curve.y1Unit", "UnitSymbol.VAr");
    b.value(&curve, "Curve.y2Unit", "UnitSymbol.VAr");
    for (k, [p, lowest, highest]) in points.into_iter().enumerate() {
        let point = b.add("CurveData", &format!("{key}:{}", k + 1), "");
        b.link(&point, "CurveData.Curve", &curve);
        b.num(&point, "CurveData.xvalue", p);
        b.num(&point, "CurveData.y1value", lowest);
        b.num(&point, "CurveData.y2value", highest);
    }
    curve
}

/// A control holding the voltage at `terminal` at `kv`.
pub fn voltage_control(b: &mut Builder, key: &str, name: &str, terminal: &str, kv: f64) -> String {
    let id = b.add("RegulatingControl", key, name);
    b.value(
        &id,
        "RegulatingControl.mode",
        "RegulatingControlModeKind.voltage",
    );
    b.link(&id, "RegulatingControl.Terminal", terminal);
    b.flag(&id, "RegulatingControl.enabled", true);
    b.flag(&id, "RegulatingControl.discrete", false);
    b.num(&id, "RegulatingControl.targetValue", kv);
    b.value(
        &id,
        "RegulatingControl.targetValueUnitMultiplier",
        "UnitMultiplier.k",
    );
    id
}

/// A control's terminal, and its target in the middle of `band`, highest and
/// lowest. A `discrete` control leaves what is within the band alone; one that
/// moves continuously has none in CGMES.
pub fn band(
    b: &mut Builder,
    control: &str,
    terminal: &str,
    band: [f64; 2],
    unit: &str,
    discrete: bool,
) {
    let [high, low] = band;
    b.link(control, "RegulatingControl.Terminal", terminal);
    b.num(control, "RegulatingControl.targetValue", (high + low) / 2.0);
    b.flag(control, "RegulatingControl.discrete", discrete);
    if discrete {
        let width = (high - low).abs();
        b.num(control, "RegulatingControl.targetDeadband", width);
    }
    b.value(control, "RegulatingControl.targetValueUnitMultiplier", unit);
}

/// What moves a tap changer to keep `mode`, `voltage`, `activePower` or
/// `reactivePower`, at `terminal` within `limits`, highest and lowest, in kV, MW
/// or Mvar.
pub fn tap_control(
    b: &mut Builder,
    (key, name): (&str, &str),
    mode: &str,
    terminal: &str,
    limits: [f64; 2],
    enabled: bool,
) -> String {
    let id = b.add("TapChangerControl", key, name);
    let kind = format!("RegulatingControlModeKind.{mode}");
    b.value(&id, "RegulatingControl.mode", &kind);
    let unit = match mode {
        "voltage" => "UnitMultiplier.k",
        _ => "UnitMultiplier.M",
    };
    band(b, &id, terminal, limits, unit, true);
    b.flag(&id, "RegulatingControl.enabled", enabled);
    id
}

/// A load of `p` and `q` at one bus, or, as CGMES has no negative loads, an
/// `EquivalentInjection` for it.
pub fn load(b: &mut Builder, key: &str, name: &str, vl: &str, p: f64, q: f64) -> String {
    let id = if p < 0.0 || q < 0.0 {
        let id = b.add("EquivalentInjection", key, name);
        b.num(&id, "EquivalentInjection.p", p);
        b.num(&id, "EquivalentInjection.q", q);
        b.flag(&id, "EquivalentInjection.regulationCapability", false);
        id
    } else {
        let id = b.add("EnergyConsumer", key, name);
        b.num(&id, "EnergyConsumer.p", p);
        b.num(&id, "EnergyConsumer.q", q);
        id
    };
    b.link(&id, "Equipment.EquipmentContainer", vl);
    b.flag(&id, "Equipment.inService", true);
    id
}

/// The note on what [`parts_by_phase`] wrote.
pub const BY_PHASE: &str = "load(s) and generator(s) that differ by phase: their phases are in the PH, and a program \
     that does not read it has them balanced, with their whole power";

/// The parts of the load or converter `id` at phases A, B and C, MW and Mvar it
/// takes there, for the PH ([`cimmodel::phases`]). `connection` is how a load
/// connects the phases (`Yn`, `D`), where the file says. A phase without power is
/// left out. `false`, and nothing done, for equipment the CIM has no phases of.
pub fn parts_by_phase(
    b: &mut Builder,
    key: &str,
    name: &str,
    id: &str,
    parts: [(f64, f64); 3],
    connection: Option<&str>,
) -> bool {
    let whole = match b.class_of(id) {
        "EnergyConsumer" => "EnergyConsumer",
        "PowerElectronicsConnection" => "PowerElectronicsConnection",
        _ => return false,
    };
    let class = format!("{whole}Phase");
    for (phase, (p, q)) in ["A", "B", "C"].into_iter().zip(parts) {
        if (p, q) == (0.0, 0.0) {
            continue;
        }
        let part = b.add(
            &class,
            &format!("{key}:phase {phase}"),
            &format!("{name} {phase}"),
        );
        b.link(&part, &format!("{class}.{whole}"), id);
        let phase = format!("SinglePhaseKind.{phase}");
        b.value(&part, &format!("{class}.phase"), &phase);
        b.num(&part, &format!("{class}.p"), p);
        b.num(&part, &format!("{class}.q"), q);
    }
    if let Some(connection) = connection.filter(|_| whole == "EnergyConsumer") {
        let kind = format!("PhaseShuntConnectionKind.{connection}");
        b.value(id, "EnergyConsumer.phaseConnection", &kind);
    }
    true
}

/// How a load follows its voltage: the shares of constant power, current and
/// impedance in its P and in its Q.
pub fn load_response(b: &mut Builder, key: &str, p: [f64; 3], q: [f64; 3]) -> String {
    let percent = |v: [f64; 3]| {
        let of = v.map(|v| format!("{:.0}", v * 100.0));
        of.join("/")
    };
    let name = format!("ZIP P {} Q {}", percent(p), percent(q));
    let id = b.add("LoadResponseCharacteristic", key, &name);
    b.flag(&id, "LoadResponseCharacteristic.exponentModel", false);
    for (power, shares) in [("p", p), ("q", q)] {
        for (kind, share) in ["Power", "Current", "Impedance"].into_iter().zip(shares) {
            let attr = format!("LoadResponseCharacteristic.{power}Constant{kind}");
            b.num(&id, &attr, share);
        }
    }
    id
}

/// A shunt of up to `maximum` equal sections, `g` and `b` siemens each, with
/// `sections` of them in.
#[allow(clippy::too_many_arguments)]
pub fn linear_shunt(
    builder: &mut Builder,
    key: &str,
    name: &str,
    vl: &str,
    kv: f64,
    (g, b): (f64, f64),
    maximum: i64,
    sections: i64,
) -> String {
    let id = builder.add("LinearShuntCompensator", key, name);
    builder.link(&id, "Equipment.EquipmentContainer", vl);
    builder.flag(&id, "Equipment.inService", true);
    builder.num(&id, "LinearShuntCompensator.bPerSection", b);
    builder.num(&id, "LinearShuntCompensator.gPerSection", g);
    shunt_sections(builder, &id, kv, maximum, sections);
    id
}

/// How many sections a shunt has, and how many of them are in.
pub fn shunt_sections(b: &mut Builder, id: &str, kv: f64, maximum: i64, sections: i64) {
    b.int(id, "ShuntCompensator.maximumSections", maximum);
    b.int(id, "ShuntCompensator.normalSections", sections);
    b.num(id, "ShuntCompensator.nomU", kv);
    b.num(id, "ShuntCompensator.sections", sections as f64);
    b.flag(id, "RegulatingCondEq.controlEnabled", false);
}

/// The topological islands of `buses`, joined where `joins` says, without the
/// `isolated` ones, each with the first of its `references` as its angle
/// reference. Returns the references beyond an island's first and the islands
/// without one.
pub fn islands(
    b: &mut Builder,
    numbers: &[u64],
    tnode: &[String],
    joins: impl Iterator<Item = (usize, usize)>,
    isolated: &[bool],
    references: &[bool],
) -> (usize, usize) {
    let n = numbers.len();
    let mut sets = UnionFind::new(n);
    for (from, to) in joins {
        sets.union(from, to);
    }
    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in (0..n).filter(|&i| !isolated[i]) {
        members.entry(sets.find(i)).or_default().push(i);
    }
    let (mut extra, mut without) = (0, 0);
    for (root, buses) in &members {
        let id = b.add(
            "TopologicalIsland",
            &format!("island:{}", numbers[*root]),
            &format!("Island {}", numbers[*root]),
        );
        for &i in buses {
            b.link(&id, "TopologicalIsland.TopologicalNodes", &tnode[i]);
        }
        let mut refs = buses.iter().filter(|&&i| references[i]);
        match refs.next() {
            Some(&r) => b.link(&id, "TopologicalIsland.AngleRefTopologicalNode", &tnode[r]),
            None => without += 1,
        }
        extra += refs.count();
    }
    (extra, without)
}

/// The zero sequence of a line that `branch_values` wrote as `id`, a line, a
/// series compensator or an equivalent branch: its impedance in ohms and, of a
/// line, both ends' shunt admittances in siemens if known. False where it is of
/// another class, which has none.
pub fn zero_sequence(b: &mut Builder, id: &str, [r, x]: [f64; 2], y: Option<[f64; 2]>) -> bool {
    match b.class_of(id) {
        "ACLineSegment" => {
            b.set_num(id, "ACLineSegment.r0", r);
            b.set_num(id, "ACLineSegment.x0", x);
            if let Some([g, y]) = y {
                b.set_num(id, "ACLineSegment.g0ch", g);
                b.set_num(id, "ACLineSegment.b0ch", y);
            }
        }
        "SeriesCompensator" => {
            b.set_num(id, "SeriesCompensator.r0", r);
            b.set_num(id, "SeriesCompensator.x0", x);
        }
        "EquivalentBranch" => {
            for end in ["12", "21"] {
                b.set_num(id, &format!("EquivalentBranch.zeroR{end}"), r);
                b.set_num(id, &format!("EquivalentBranch.zeroX{end}"), x);
            }
        }
        _ => return false,
    }
    true
}

/// Where each of `all` is, by its id: the longitude and latitude of its points.
pub fn locations(b: &mut Builder, all: Vec<(String, Vec<[f64; 2]>)>) {
    let system = b.add("CoordinateSystem", "wgs84", "WGS 84");
    let urn = "urn:ogc:def:crs:EPSG::4326";
    b.text(&system, "CoordinateSystem.crsUrn", urn);
    for (id, points) in all {
        let location = b.add("Location", &format!("location:{id}"), "");
        b.link(&location, "Location.CoordinateSystem", &system);
        b.link(&location, "Location.PowerSystemResources", &id);
        for (k, [x, y]) in points.into_iter().enumerate() {
            let point = b.add("PositionPoint", &format!("location:{id}:{}", k + 1), "");
            b.link(&point, "PositionPoint.Location", &location);
            b.int(&point, "PositionPoint.sequenceNumber", k as i64 + 1);
            b.num(&point, "PositionPoint.xPosition", x);
            b.num(&point, "PositionPoint.yPosition", y);
        }
    }
}

/// What the SV holds, gathered while the equipment is built.
#[derive(Default)]
pub struct SvState {
    /// Topological node, kV, degrees.
    pub voltage: Vec<(String, f64, f64)>,
    /// Terminal, MW, MVAr, load sign.
    pub flow: Vec<(String, f64, f64)>,
    /// Conducting equipment, in service. What is not here gets its
    /// `Equipment.inService`: see [`SvState::write`].
    pub status: Vec<(String, bool)>,
    /// Phase tap changers, at their step.
    pub taps: Vec<(String, i64)>,
    /// Shunt compensators, with the sections that are in.
    pub sections: Vec<(String, i64)>,
    /// Switches, open.
    pub switches: Vec<(String, bool)>,
}

impl SvState {
    /// Writes the state, with a status for all conducting equipment: CGMES asks for
    /// one on whatever is energized, the busbars and breakers that a source has no
    /// row for included.
    pub fn write(mut self, b: &mut Builder) {
        self.complete_status(b);
        for (tn, v, angle) in self.voltage {
            let id = b.add("SvVoltage", &format!("sv voltage:{tn}"), "");
            b.link(&id, "SvVoltage.TopologicalNode", &tn);
            b.num(&id, "SvVoltage.v", v);
            b.num(&id, "SvVoltage.angle", angle);
        }
        for (t, p, q) in self.flow {
            let id = b.add("SvPowerFlow", &format!("sv flow:{t}"), "");
            b.link(&id, "SvPowerFlow.Terminal", &t);
            b.num(&id, "SvPowerFlow.p", p);
            b.num(&id, "SvPowerFlow.q", q);
        }
        for (eq, on) in self.status {
            let id = b.add("SvStatus", &format!("sv status:{eq}"), "");
            b.link(&id, "SvStatus.ConductingEquipment", &eq);
            b.flag(&id, "SvStatus.inService", on);
        }
        for (tc, step) in self.taps {
            let id = b.add("SvTapStep", &format!("sv tap:{tc}"), "");
            b.link(&id, "SvTapStep.TapChanger", &tc);
            b.num(&id, "SvTapStep.position", step as f64);
        }
        for (sw, open) in self.switches {
            let id = b.add("SvSwitch", &format!("sv switch:{sw}"), "");
            b.link(&id, "SvSwitch.Switch", &sw);
            b.flag(&id, "SvSwitch.open", open);
        }
        for (sc, sections) in self.sections {
            let id = b.add(
                "SvShuntCompensatorSections",
                &format!("sv sections:{sc}"),
                "",
            );
            b.link(&id, "SvShuntCompensatorSections.ShuntCompensator", &sc);
            b.num(&id, "SvShuntCompensatorSections.sections", sections as f64);
        }
    }

    fn complete_status(&mut self, b: &Builder) {
        let given: HashSet<&str> = self.status.iter().map(|(id, _)| id.as_str()).collect();
        let mut rest = Vec::new();
        for class in type_registry().concrete_descendants("ConductingEquipment") {
            for id in b.ds.by_type.get(class).into_iter().flatten() {
                if !given.contains(id.as_str())
                    && let Some(on) = b.ds.entries[id].get_bool("Equipment.inService")
                {
                    rest.push((id.clone(), on));
                }
            }
        }
        self.status.extend(rest);
    }
}
