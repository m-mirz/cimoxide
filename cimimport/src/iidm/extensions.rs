//! The extensions that say something CGMES has a class or an attribute for.
//! The others are kept as source data.
//!
//! - **Slack**: a `slackTerminal` is at the node whose machine takes the
//!   imbalance, which in CGMES is the machine with the first priority as the
//!   reference of the angles and a share of 1. The priorities and the shares that
//!   the file itself has go before that. `referenceTerminals` say which node the
//!   load flow took as the reference.
//! - **Shares** of the imbalance are the participation factors, or as PowSyBl
//!   takes them without one, the highest active power by the droop.
//! - **Sequences**: IIDM has every impedance in ohms, and CGMES a machine's per
//!   unit of its rating. A step-up transformer that is a part of the generator is
//!   added to the reactances of the positive sequence, as the machine stands at
//!   the transformer's other side.
//! - **Clocks** count from side 1 there and from the end of the highest voltage
//!   here.
//! - **Loads** are fixed or vary with their group (`detail`): fixed ones are
//!   `NonConformLoad`s, and the others `ConformLoad`s with a fixed part.

use super::branches::terminal_of;
use super::map::Map;
use super::parse::Element;
use crate::grid::{self, positive};

/// A generator that was written.
pub(super) struct MachineAt {
    /// Its id in the file, and those of the machine and its unit.
    pub element: String,
    pub id: String,
    pub unit: String,
    /// The first node of the topological node it is at.
    pub root: usize,
    pub on: bool,
    /// Its highest active power, MW.
    pub most: f64,
    /// MVA and kV.
    pub rated: [f64; 2],
}

/// How a winding is connected, as `connectionType` says or else `default`: the
/// `WindingConnection`, and whether it is earthed.
pub(super) fn connection(kind: Option<&str>, default: &'static str) -> (&'static str, bool) {
    match kind.unwrap_or(default) {
        "Y_GROUNDED" => ("Yn", true),
        "Y" => ("Y", false),
        _ => ("D", false),
    }
}

impl<'a> Map<'a> {
    /// The extension `name` of the element `id`, which counts as read then.
    pub fn extension(&mut self, id: &str, name: &str) -> Option<&'a Element> {
        let found = self.extended(id, name)?;
        self.read.insert((id.into(), name.into()));
        Some(found)
    }

    /// As [`extension`](Self::extension), without counting it as read.
    pub fn extended(&self, id: &str, name: &str) -> Option<&'a Element> {
        self.extensions.get(&(id, name)).copied()
    }

    /// The elements with an extension `name`, by their ids in the file's order.
    fn extended_by(&self, name: &'static str) -> Vec<(&'a str, &'a Element)> {
        let all = self.others.get("extension").into_iter().flatten();
        all.flat_map(|e| e.all(name).map(|x| (e.id(), x))).collect()
    }

    /// What is about elements that all are written by now.
    pub(super) fn extend(&mut self) {
        self.shares();
        self.priorities();
        self.machine_sequences();
        self.busbar_currents();
        self.positions();
    }

    // --- The slack ---

    fn shares(&mut self) {
        let machines = std::mem::take(&mut self.machines);
        for m in &machines {
            let Some(x) = self.extension(&m.element, "activePowerControl") else {
                continue;
            };
            let droop = x.num("droop").filter(|d| positive(*d));
            if let Some(droop) = droop {
                self.b.num(&m.unit, "GeneratingUnit.governorSCD", droop);
            }
            let share = match x.num("participationFactor") {
                _ if !x.is("participate") => 0.0,
                Some(share) if share >= 0.0 => share,
                _ => m.most / droop.unwrap_or(1.0),
            };
            self.b.set_num(&m.unit, "GeneratingUnit.normalPF", share);
            self.shared |= share > 0.0;
            let range = ["minTargetP", "maxTargetP"];
            if range.iter().any(|name| x.get(name).is_some()) {
                self.lose(
                    x,
                    Self::some(x, &range),
                    "generator(s) with other limits for the control of their active power left out",
                );
            }
        }
        self.machines = machines;
    }

    fn priorities(&mut self) {
        let machines = std::mem::take(&mut self.machines);
        let mut any = false;
        for (id, x) in self.extended_by("referencePriorities") {
            for priority in x.all("referencePriority") {
                let of = priority.int("priority").unwrap_or(0);
                let machine = machines.iter().find(|m| m.element == priority.id());
                if let Some(m) = machine.filter(|_| of > 0) {
                    let attr = "SynchronousMachine.referencePriority";
                    self.b.clear(&m.id, attr);
                    self.b.int(&m.id, attr, of);
                    self.read.insert((id.into(), x.name.clone()));
                    any = true;
                }
            }
        }
        for (id, x) in self.extended_by("referenceTerminals") {
            for terminal in x.all("referenceTerminal") {
                let at = terminal_of(terminal).and_then(|at| self.terminals.get(&at));
                let root = at.map(|(_, point)| self.root[*point]);
                if let Some(root) = root.filter(|root| self.volts.contains_key(root)) {
                    self.references.push(root);
                    self.read.insert((id.into(), x.name.clone()));
                }
            }
        }
        for (id, x) in self.extended_by("slackTerminal") {
            let at = terminal_of(x).and_then(|at| self.terminals.get(&at));
            let Some(root) = at.map(|(_, point)| self.root[*point]) else {
                continue;
            };
            self.slack.push(root);
            let there = machines.iter().filter(|m| m.on && m.root == root);
            let largest = there.max_by(|a, b| a.most.total_cmp(&b.most));
            match largest {
                Some(m) => {
                    if !any {
                        let attr = "SynchronousMachine.referencePriority";
                        self.b.clear(&m.id, attr);
                        self.b.int(&m.id, attr, 1);
                    }
                    if !self.shared {
                        self.b.set_num(&m.unit, "GeneratingUnit.normalPF", 1.0);
                    }
                }
                None if self.volts.contains_key(&root) => {}
                None => continue,
            }
            self.read.insert((id.into(), x.name.clone()));
        }
        self.machines = machines;
    }

    // --- Short circuits ---

    fn machine_sequences(&mut self) {
        let machines = std::mem::take(&mut self.machines);
        for m in &machines {
            let per_unit = m.rated[0] / (m.rated[1] * m.rated[1]);
            if let Some(x) = self.extension(&m.element, "generatorShortCircuit") {
                self.short_circuit = true;
                let step_up = x.or("stepUpTransformerX", 0.0);
                for name in ["directSubtransX", "directTransX"] {
                    if let Some(v) = x.num(name).filter(|v| positive(*v)) {
                        let attr = format!("SynchronousMachine.satD{}", &name[1..]);
                        self.b.num(&m.id, &attr, (v + step_up) * per_unit);
                    }
                }
            }
            if let Some(x) = self.extension(&m.element, "generatorFortescue") {
                self.short_circuit = true;
                for (name, attr) in [("rn", "r2"), ("xn", "x2"), ("rz", "r0"), ("xz", "x0")] {
                    if let Some(v) = x.num(name) {
                        let attr = format!("SynchronousMachine.{attr}");
                        self.b.num(&m.id, &attr, v * per_unit);
                    }
                }
                let earthed = x.is("grounded");
                self.b.flag(&m.id, "SynchronousMachine.earthing", earthed);
                if earthed {
                    for part in ["R", "X"] {
                        let v = x.or(&format!("grounding{part}"), 0.0);
                        let attr = format!("SynchronousMachine.earthingStarPoint{part}");
                        self.b.num(&m.id, &attr, v);
                    }
                }
            }
        }
        self.machines = machines;
    }

    /// The zero sequence of the line `id`, which is `of` in the file.
    pub(super) fn line_sequence(&mut self, id: &str, of: &Element) {
        let name = "lineFortescue";
        let Some(x) = self.extended(of.id(), name) else {
            return;
        };
        let [Some(r), Some(xz)] = [x.num("rz"), x.num("xz")] else {
            return;
        };
        let known = ["g1z", "g2z", "b1z", "b2z"].map(|name| x.num(name));
        let y = match known {
            [Some(g1), Some(g2), Some(b1), Some(b2)] => Some([g1 + g2, b1 + b2]),
            _ => {
                self.note(
                    "line(s) whose zero sequence has no shunt admittances in the file, which a \
                     validation misses",
                );
                None
            }
        };
        if !grid::zero_sequence(&mut self.b, id, [r, xz], y) {
            return;
        }
        self.short_circuit = true;
        self.read.insert((of.id().into(), name.into()));
        if known[0] != known[1] || known[2] != known[3] {
            self.lose(
                x,
                Self::some(x, &["g1z", "g2z", "b1z", "b2z"]),
                "line(s) whose zero sequence shunts at the two ends differ: written as spread evenly",
            );
        }
        let open = ["openPhaseA", "openPhaseB", "openPhaseC"];
        if open.iter().any(|phase| x.is(phase)) {
            self.lose(
                x,
                Self::some(x, &open),
                "line(s) with an open phase, written with all of them closed",
            );
        }
    }

    /// The clock of each side of the transformer `of`, side 1 having 0.
    pub(super) fn clocks(&mut self, of: &Element, sides: usize) -> Option<Vec<i64>> {
        let (name, of_sides) = match sides {
            2 => (
                "twoWindingsTransformerPhaseAngleClock",
                &["phaseAngleClock"][..],
            ),
            _ => (
                "threeWindingsTransformerPhaseAngleClock",
                &["phaseAngleClockLeg2", "phaseAngleClockLeg3"][..],
            ),
        };
        let x = self.extension(of.id(), name)?;
        self.short_circuit = true;
        let clocks = of_sides.iter().map(|name| x.int(name).unwrap_or(0));
        Some(std::iter::once(0).chain(clocks).collect())
    }

    /// The zero sequence and the connection of the transformer end `end`, which
    /// is side `side` of the `count` of `of`. `scale` turns the file's ohms into
    /// those at the end, and is 0 where another end has the impedance.
    pub(super) fn end_sequence(
        &mut self,
        end: &str,
        of: &Element,
        (side, count): (usize, usize),
        scale: f64,
    ) {
        let (name, suffix) = match count {
            2 => ("twoWindingsTransformerFortescue", side.to_string()),
            _ => ("threeWindingsTransformerFortescue", String::new()),
        };
        let Some(whole) = self.extension(of.id(), name) else {
            return;
        };
        let leg = match count {
            2 => Some(whole),
            _ => whole.child(&format!("leg{side}")),
        };
        let Some(x) = leg else {
            return;
        };
        self.short_circuit = true;
        let default = ["DELTA", "Y_GROUNDED", "DELTA"][side - 1];
        let kind = x.get(&format!("connectionType{suffix}"));
        let (kind, earthed) = connection(kind, default);
        let kind = format!("WindingConnection.{kind}");
        let b = &mut self.b;
        b.set_value(end, "PowerTransformerEnd.connectionKind", &kind);
        b.set_flag(end, "TransformerEnd.grounded", earthed);
        if earthed {
            for part in ["r", "x"] {
                let name = format!("grounding{}{suffix}", part.to_uppercase());
                let attr = format!("TransformerEnd.{part}ground");
                b.set_num(end, &attr, x.or(&name, 0.0));
            }
        }
        match [x.num("rz"), x.num("xz")] {
            [Some(r), Some(xz)] => {
                b.set_num(end, "PowerTransformerEnd.r0", r * scale);
                b.set_num(end, "PowerTransformerEnd.x0", xz * scale);
            }
            _ => self.note(
                "winding(s) without an impedance of the zero sequence in the file, which a \
                 validation misses",
            ),
        }
        if x.get("freeFluxes") != Some("false") {
            self.b.set_num(end, "PowerTransformerEnd.g0", 0.0);
            self.b.set_num(end, "PowerTransformerEnd.b0", 0.0);
        } else if count == 3 || side == 1 {
            // It does not say at which side.
            self.lose(
                x,
                Self::some(x, &["freeFluxes", "xm"]),
                "transformer(s) whose core takes a flux in the zero sequence: written without \
                 its admittance",
            );
        }
    }

    /// The peak current that the busbars of a voltage level may carry.
    fn busbar_currents(&mut self) {
        let name = "identifiableShortCircuit";
        for (id, x) in self.extended_by(name) {
            let level = self.levels.iter().find(|l| l.element.id() == id);
            let topology = level.and_then(|l| l.element.child("nodeBreakerTopology"));
            let bars: Vec<&str> = match topology {
                Some(topology) => topology.all("busbarSection").map(Element::id).collect(),
                None => vec![id],
            };
            let bars: Vec<String> = (bars.iter())
                .filter_map(|bar| self.ids.get(*bar))
                .filter(|bar| self.b.class_of(bar) == "BusbarSection")
                .cloned()
                .collect();
            let Some(most) = x.num("ipMax").filter(|_| !bars.is_empty()) else {
                continue;
            };
            for bar in bars {
                self.b.set_num(&bar, "BusbarSection.ipMax", most);
            }
            self.short_circuit = true;
            self.read.insert((id.into(), name.into()));
            if x.get("ipMin").is_some() {
                self.lose(
                    x,
                    Self::some(x, &["ipMin"]),
                    "lowest short-circuit current(s) of a voltage level left out",
                );
            }
        }
    }

    // --- Places ---

    fn positions(&mut self) {
        let mut all = Vec::new();
        for name in ["substationPosition", "linePosition"] {
            for (id, x) in self.extended_by(name) {
                let points: Vec<[f64; 2]> = (x.all("coordinate"))
                    .filter_map(|c| Some([c.num("longitude")?, c.num("latitude")?]))
                    .collect();
                if let Some(of) = self.ids.get(id).filter(|_| !points.is_empty())
                    && self.read.insert((id.into(), name.into()))
                {
                    all.push((of.clone(), points));
                }
            }
        }
        self.placed = !all.is_empty();
        if self.placed {
            grid::locations(&mut self.b, all);
        }
    }
}
