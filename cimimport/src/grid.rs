//! Bus-branch building blocks the converters share: a bus as a busbar with
//! its nodes, terminals, breakers at branch ends, current limits, generator
//! kinds and the SV.
//!
//! Each block adds its objects through [`Builder`] in a fixed order, so a
//! converter calling them in its source's order writes the same files every
//! time.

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

/// Above zero, and so not NaN.
pub fn positive(v: f64) -> bool {
    v > 0.0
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
pub fn machine_kind(pmin: f64, pmax: f64, p: f64) -> (&'static str, &'static str) {
    match (pmin < 0.0, pmax > 0.0) {
        (false, true) => ("generator", "generator"),
        (true, true) if p < 0.0 => ("generatorOrMotor", "motor"),
        (true, true) => ("generatorOrMotor", "generator"),
        (true, false) => ("motor", "motor"),
        (false, false) => ("condenser", "condenser"),
    }
}

/// What the SV holds, gathered while the equipment is built.
#[derive(Default)]
pub struct SvState {
    /// Topological node, kV, degrees.
    pub voltage: Vec<(String, f64, f64)>,
    /// Terminal, MW, MVAr, load sign.
    pub flow: Vec<(String, f64, f64)>,
    /// Conducting equipment, in service.
    pub status: Vec<(String, bool)>,
    /// Phase tap changers, at their step.
    pub taps: Vec<(String, i64)>,
    /// Shunt compensators, each with its one section.
    pub sections: Vec<String>,
    /// Switches, open.
    pub switches: Vec<(String, bool)>,
}

impl SvState {
    pub fn write(self, b: &mut Builder) {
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
        for sc in self.sections {
            let id = b.add(
                "SvShuntCompensatorSections",
                &format!("sv sections:{sc}"),
                "",
            );
            b.link(&id, "SvShuntCompensatorSections.ShuntCompensator", &sc);
            b.num(&id, "SvShuntCompensatorSections.sections", 1.0);
        }
    }
}
