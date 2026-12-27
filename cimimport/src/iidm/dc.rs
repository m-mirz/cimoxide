//! Direct current: links of two converter stations, and DC grids of nodes.
//!
//! **Links.** An `hvdcLine` between two stations has its power set at the
//! rectifier's AC side, and each station loses a share of what it takes in. CGMES
//! has the converters, what each loses in MW, and nodes between: a line segment
//! from pole to pole, and a ground at each converter for the way back. The
//! rectifier holds the power and the inverter the DC voltage.
//!
//! **Grids.** `dcNode`s with what joins them map one to one. Their converters
//! count power as CGMES does, as what they take from the AC grid.
//!
//! A station's set point of reactive power is what it gives, as a generator's.
//! A converter's in a DC grid is what it takes.

use std::collections::{BTreeMap, HashMap};

use super::branches::terminal_of;
use super::injections::Regulation;
use super::map::{End, Item, Map, describe, key_of, name_of, named};
use super::parse::Element;
use crate::dc::{self, Operation};
use crate::grid::{UNLIMITED, UnionFind, capability_curve, positive};
use crate::source::Value;

/// The least current a converter is rated for, A: CGMES has no 0.
const LEAST_CURRENT: f64 = 1.0;

/// The voltage and the current of a rectifier's DC side and an inverter's
/// powers, of a link of `ohms` at `kv` that takes `p` MW, where the stations lose
/// the shares `lost` of what comes in.
struct Link {
    amps: f64,
    /// Volts at the inverter, kV.
    volts: f64,
    /// What the inverter takes from the AC grid, so below 0.
    p: f64,
    /// MW lost in the rectifier and in the inverter.
    losses: [f64; 2],
}

impl Link {
    fn of(p: f64, kv: f64, ohms: f64, lost: [f64; 2]) -> Self {
        let first = p * lost[0];
        let sent = p - first;
        let ka = sent / kv;
        let arrives = sent - ohms * ka * ka;
        let second = arrives * lost[1];
        Self {
            amps: ka * 1e3,
            volts: kv - ohms * ka,
            p: second - arrives,
            losses: [first, second],
        }
    }
}

/// The reactive power that goes with `p` at a power factor: line-commutated
/// converters take some either way.
fn commutated(p: f64, factor: f64) -> f64 {
    let factor = factor.abs().clamp(0.01, 1.0);
    p.abs() * factor.acos().tan()
}

/// What a line-commutated converter has besides.
struct Commutated {
    rectifies: bool,
    /// Whether it holds the DC voltage, and not the power.
    volts: bool,
    factor: f64,
    /// A, now and at most.
    amps: f64,
    rated: f64,
}

impl Map<'_> {
    pub(super) fn direct_current(&mut self) {
        self.links();
        self.dc_grids();
    }

    // --- Links of two stations ---

    fn links(&mut self) {
        let mut stations: HashMap<String, (Item, bool)> = HashMap::new();
        for (name, source) in [
            ("vscConverterStation", true),
            ("lccConverterStation", false),
        ] {
            for item in self.take(name) {
                stations.insert(item.element.id().into(), (item, source));
            }
        }
        for line in self.others.remove("hvdcLine").unwrap_or_default() {
            let ids = ["converterStation1", "converterStation2"].map(|name| {
                let id = line.get(name).unwrap_or_default();
                let placed = |(item, _): &(Item, bool)| item.ends[0].is_some();
                stations.get(id).is_some_and(placed).then_some(id)
            });
            let kv = line.or("nominalV", 0.0);
            let [Some(a), Some(b)] = ids else {
                self.lose(
                    line,
                    line.row(),
                    "DC link(s) without a converter station at each end left out",
                );
                continue;
            };
            if a == b || !positive(kv) {
                self.lose(
                    line,
                    line.row(),
                    "DC link(s) without a nominal voltage or between a station and itself left out",
                );
                continue;
            }
            let ends = [a, b].map(|id| stations.remove(id).expect("a station that was found"));
            self.link(line, kv, ends);
        }
        let mut left: Vec<_> = stations.into_values().collect();
        left.sort_by(|a, b| a.0.key.cmp(&b.0.key));
        for (item, _) in left {
            let e = item.element;
            self.lose(e, e.row(), "converter station(s) of no DC link left out");
        }
    }

    fn link(&mut self, line: &Element, kv: f64, stations: [(Item, bool); 2]) {
        let (key, name) = (key_of(line.id()), name_of(line));
        let ends = [0, 1].map(|k| stations[k].0.ends[0].expect("a station that is placed"));
        let on = ends.iter().all(|end| end.on);
        let first = line.get("convertersMode") != Some("SIDE_1_INVERTER_SIDE_2_RECTIFIER");
        // The place of the rectifier and of the inverter.
        let order = if first { [0, 1] } else { [1, 0] };
        let power = line.or("activePowerSetpoint", 0.0);
        let ohms = line.or("r", 0.0).max(0.0);
        let lost = order.map(|k| stations[k].0.element.or("lossFactor", 0.0) / 100.0);
        let link = Link::of(power, kv, ohms, lost);
        let most = line.num("maxP").filter(|p| positive(*p));
        let most = most.unwrap_or(0.0).max(power.abs());

        let region = self.level_at(ends[0]).region.clone();
        let b = &mut self.b;
        let container = b.add("DCLine", &format!("{key}:line"), name);
        b.link(&container, "DCLine.Region", &region);
        for k in ["1", "2"] {
            let alias = format!("CGMES.DCTerminal{k}");
            self.call(line, &alias, &format!("{key}:t{k}"));
        }
        let nodes = [0, 1].map(|k| {
            let e = stations[k].0.element;
            let key = &stations[k].0.key;
            let substation = self.level_at(ends[k]).substation.clone();
            let title = format!("{} unit", name_of(e));
            let b = &mut self.b;
            let unit = dc::unit(b, (&format!("{key}:unit"), &title), &substation, false);
            let of = format!("{} DC", name_of(e));
            (dc::node(b, &format!("{key}:dc"), &of, &unit), unit)
        });
        let b = &mut self.b;
        let id = dc::segment(b, (&key, name), &container, ohms, kv, on);
        describe(b, &id, line);
        for (k, (node, _)) in nodes.iter().enumerate() {
            dc::terminal(b, "DCTerminal", (&key, k + 1), (&id, name), node, on);
        }
        self.ids.insert(line.id().into(), id);
        self.general(line);

        for (place, k) in order.into_iter().enumerate() {
            let (item, source) = &stations[k];
            let (node, unit) = &nodes[k];
            let e = item.element;
            let rectifies = place == 0;
            let (p, volts) = [(power, kv), (link.p, link.volts)][place];
            let class = ["CsConverter", "VsConverter"][usize::from(*source)];
            let id = self.converter(class, item, unit, on);
            self.connect_dc(item, &id, [(node, on), (node, on)], Some((unit, kv)), on);

            let regulation = Regulation::of(e);
            let factor = e.or("powerFactor", 1.0);
            let q = match source {
                // A station counts it the other way.
                true => -reactive_target(e),
                false => commutated(p, factor),
            };
            let of = Operation {
                p,
                q,
                rated: kv,
                volts,
                amps: link.amps,
                ac_volts: self.volts_at(ends[k]),
                base: most.max(p.hypot(q)).max(1.0),
                idle_loss: 0.0,
                loss: link.losses[place],
            };
            dc::converter_values(&mut self.b, &id, &of, on);
            // A share of the power is so much for each ampere.
            let each = match link.amps.abs() > 0.0 {
                true => (of.loss / link.amps).abs(),
                false => lost[place] * kv / 1e3,
            };
            if positive(each) {
                self.b.num(&id, "ACDCConverter.switchingLoss", each);
            }
            if positive(most) && most < 1e9 {
                self.b.num(&id, "ACDCConverter.maxP", most);
                self.b.num(&id, "ACDCConverter.minP", -most);
            }
            if *source {
                let active = if rectifies { "pPcc" } else { "udc" };
                self.source(&id, item, &of, active, &regulation);
            } else {
                let of = Commutated {
                    rectifies,
                    volts: !rectifies,
                    factor,
                    amps: link.amps,
                    rated: most / kv * 1e3,
                };
                self.commutated(&id, &of);
            }
            let known = !source || !regulation.on || regulation.mode == "REACTIVE_POWER";
            self.converter_flow(item, (p, known.then_some(q)), on);
        }
        if on && !self.volts.is_empty() {
            let tops = nodes.iter().map(|(node, _)| &node[1]);
            dc::island(&mut self.b, (&format!("{key}:island"), name), tops);
        }
    }

    // --- What all converters share ---

    /// kV at `end`: the file's, or the nominal.
    fn volts_at(&self, end: End) -> f64 {
        let known = self.volts.get(&self.root[end.point]);
        known.map_or(self.level_at(end).kv, |(v, _)| *v)
    }

    /// A converter of `class` in `unit`, with its AC terminals.
    fn converter(&mut self, class: &str, item: &Item, unit: &str, on: bool) -> String {
        let (e, key) = (item.element, item.key.as_str());
        let id = self.b.add(class, key, name_of(e));
        describe(&mut self.b, &id, e);
        self.b.link(&id, "Equipment.EquipmentContainer", unit);
        self.ids.insert(e.id().into(), id.clone());
        self.service(&id, on);
        for (k, end) in item.ends.iter().flatten().enumerate() {
            let (side, end) = (k + 1, *end);
            self.call(
                e,
                &format!("CGMES.Terminal{side}"),
                &format!("{key}:t{side}"),
            );
            self.connect((&id, key), (e.id(), side), end);
        }
        self.general(e);
        id
    }

    /// The DC terminals of a converter, numbered after its AC ones: positive and
    /// negative at the nodes given and connected as they say. With `ground`, a
    /// unit and its kV, the negative one is at a ground there.
    fn connect_dc(
        &mut self,
        item: &Item,
        id: &str,
        at: [(&[String; 2], bool); 2],
        ground: Option<(&str, f64)>,
        on: bool,
    ) {
        let (e, key) = (item.element, item.key.as_str());
        let name = name_of(e);
        let ac = item.ends.iter().flatten().count();
        for k in [1, 2] {
            let alias = format!("CGMES.DCTerminal{k}");
            self.call(e, &alias, &format!("{key}:t{}", ac + k));
        }
        let b = &mut self.b;
        let grounded = ground.map(|(unit, kv)| {
            let of = (format!("{key}:ground"), format!("{name} ground"));
            dc::grounded_node(b, (&of.0, &of.1), unit, kv, on)
        });
        for (k, pole) in ["positive", "negative"].into_iter().enumerate() {
            let (node, on) = at[k];
            let node = match (&grounded, k) {
                (Some(ground), 1) => ground,
                _ => node,
            };
            let class = "ACDCConverterDCTerminal";
            let t = dc::terminal(b, class, (key, ac + k + 1), (id, name), node, on);
            dc::polarity(b, &t, pole);
        }
    }

    /// What a voltage source converter has: what it holds, and its limits.
    fn source(
        &mut self,
        id: &str,
        item: &Item,
        of: &Operation,
        active: &str,
        regulation: &Regulation,
    ) {
        let e = item.element;
        let target = regulation.target.filter(|kv| positive(*kv));
        let holds = regulation.on && regulation.mode == "VOLTAGE" && target.is_some();
        let reactive = ["reactivePcc", "voltagePcc"][usize::from(holds)];
        dc::source_values(&mut self.b, id, of, active, reactive);
        if let Some(kv) = target.filter(|_| holds) {
            self.b.num(id, "VsConverter.targetUpcc", kv);
        }
        self.point_of_coupling(id, e, regulation.at.as_ref().filter(|_| holds));
        if e.children.iter().any(|c| c.name.starts_with("reactiveCap"))
            || e.child("minMaxReactiveLimits").is_some()
        {
            let ([low, high], mut points) = self.reactive(e);
            if points.len() < 2 && low < high && low > -UNLIMITED && high < UNLIMITED {
                points = [-of.base, of.base].map(|p| [p, low, high]).to_vec();
            }
            if points.len() > 1 && low < high {
                let key = format!("{}:capability", item.key);
                let name = format!("{} capability", name_of(e));
                let b = &mut self.b;
                let curve = capability_curve(b, "VsCapabilityCurve", &key, &name, points);
                b.link(id, "VsConverter.CapabilityCurve", &curve);
            }
        }
    }

    /// The terminal at which a converter holds what it does, if at another's.
    fn point_of_coupling(&mut self, id: &str, e: &Element, at: Option<&(String, usize)>) {
        let Some(at) = at.filter(|at| at.0 != e.id()) else {
            return;
        };
        match self.terminals.get(at) {
            Some((t, _)) => self.b.link(id, "ACDCConverter.PccTerminal", &t.clone()),
            None => self.lose(
                e,
                vec![("pccTerminal".into(), Value::Text(at.0.clone()))],
                "converter(s) that hold what they do at a terminal that is not in the model: \
                 written as at their own",
            ),
        }
    }

    fn commutated(&mut self, id: &str, of: &Commutated) {
        let b = &mut self.b;
        let mode = if of.rectifies {
            "rectifier"
        } else {
            "inverter"
        };
        let mode = format!("CsOperatingModeKind.{mode}");
        b.value(id, "CsConverter.operatingMode", &mode);
        let holds = if of.volts { "dcVoltage" } else { "activePower" };
        let holds = format!("CsPpccControlKind.{holds}");
        b.value(id, "CsConverter.pPccControl", &holds);
        let amps = of.amps.abs().max(LEAST_CURRENT);
        b.num(id, "CsConverter.targetIdc", amps);
        b.num(id, "CsConverter.ratedIdc", of.rated.max(amps));
        // Without the overlap of the valves the power factor is the angle's cosine.
        let angle = of.factor.abs().clamp(0.01, 1.0).acos().to_degrees();
        // Either is the rest of a half turn to the other, then, too.
        let [alpha, gamma] = match of.rectifies {
            true => [angle, 180.0 - angle],
            false => [180.0 - angle, angle],
        };
        b.num(id, "CsConverter.alpha", alpha);
        b.num(id, "CsConverter.gamma", gamma);
    }

    /// What goes into a converter at its AC terminals: what the file says, or
    /// else `p` and `q` shared by them, if known.
    fn converter_flow(&mut self, item: &Item, (p, q): (f64, Option<f64>), on: bool) {
        let e = item.element;
        let ends: Vec<usize> = (0..item.ends.len())
            .filter(|k| item.ends[*k].is_some())
            .collect();
        for k in &ends {
            let Some((t, _)) = self.terminals.get(&(e.id().to_string(), k + 1)).cloned() else {
                continue;
            };
            let of = |name: &str| e.num(&format!("{name}{}", k + 1)).or(e.num(name));
            let share = ends.len() as f64;
            let p = of("p").unwrap_or(p / share);
            let q = of("q").or(q.map(|q| q / share));
            match q {
                _ if !on => self.sv.flow.push((t, 0.0, 0.0)),
                Some(q) => self.sv.flow.push((t, p, q)),
                None => {}
            }
        }
    }

    // --- Grids ---

    fn dc_grids(&mut self) {
        let nodes = self.others.remove("dcNode").unwrap_or_default();
        if nodes.is_empty() {
            return;
        }
        let index: HashMap<&str, usize> = (nodes.iter().enumerate())
            .map(|(i, e)| (e.id(), i))
            .collect();
        let kv: Vec<f64> = (nodes.iter())
            .map(|e| e.num("nominalV").filter(|v| positive(*v)).unwrap_or(1.0))
            .collect();
        let ends = |e: &Element| {
            let of = |name: &str| index.get(e.get(name)?).copied();
            Some([of("dcNode1")?, of("dcNode2")?])
        };
        let mut found: [Vec<(&Element, [usize; 2])>; 2] = Default::default();
        for (k, name) in ["dcSwitch", "dcLine"].into_iter().enumerate() {
            for e in self.others.remove(name).unwrap_or_default() {
                match ends(e) {
                    Some(at) => found[k].push((e, at)),
                    None => self.astray(e),
                }
            }
        }
        let [switches, lines] = found;
        let mut converters: Vec<(Item, bool, [usize; 2])> = Vec::new();
        for (name, source) in [
            ("voltageSourceConverter", true),
            ("lineCommutatedConverter", false),
        ] {
            for item in self.take(name) {
                match ends(item.element).filter(|_| item.ends[0].is_some()) {
                    Some(at) => converters.push((item, source, at)),
                    None => self.astray(item.element),
                }
            }
        }

        // The grids, whatever is open in them, and the nodes that are one.
        let mut grids = UnionFind::new(nodes.len());
        let mut one = UnionFind::new(nodes.len());
        let joins = (switches.iter().chain(&lines).map(|(_, at)| *at))
            .chain(converters.iter().map(|(_, _, at)| *at));
        for [a, b] in joins {
            grids.union(a, b);
        }
        for (e, [a, b]) in &switches {
            if !e.is("open") {
                one.union(*a, *b);
            }
        }
        let grid: Vec<usize> = (0..nodes.len()).map(|i| grids.find(i)).collect();
        let root: Vec<usize> = (0..nodes.len()).map(|i| one.find(i)).collect();

        // A node is with the converter at it, or else on the line.
        let mut container: Vec<Option<String>> = vec![None; nodes.len()];
        let mut units: Vec<String> = Vec::new();
        let mut known: HashMap<String, String> = HashMap::new();
        let grounds = self.others.remove("dcGround").unwrap_or_default();
        let grounded: Vec<usize> = (grounds.iter())
            .filter(|e| e.is("connected"))
            .filter_map(|e| index.get(e.get("dcNode")?).map(|i| root[*i]))
            .collect();
        for (item, _, at) in &converters {
            let e = item.element;
            let end = item.ends[0].expect("a converter that is placed");
            let key = match named(e, "CGMES.DCConverterUnit") {
                Some(unit) => {
                    self.uses(e, "CGMES.DCConverterUnit");
                    key_of(unit)
                }
                None => format!("{}:unit", item.key),
            };
            let unit = match known.get(&key) {
                // Two converters of one unit are its two poles.
                Some(unit) => {
                    let mode = "DCConverterOperatingModeKind.bipolar";
                    self.b
                        .set_value(unit, "DCConverterUnit.operationMode", mode);
                    unit.clone()
                }
                None => {
                    let metallic = !at.iter().any(|i| grounded.contains(&root[*i]));
                    let substation = self.level_at(end).substation.clone();
                    let name = format!("{} unit", name_of(e));
                    let unit = dc::unit(&mut self.b, (&key, &name), &substation, metallic);
                    known.insert(key, unit.clone());
                    unit
                }
            };
            for i in at {
                container[*i].get_or_insert_with(|| unit.clone());
            }
            units.push(unit);
        }
        let mut line_of: BTreeMap<usize, String> = BTreeMap::new();
        for &g in &grid {
            if line_of.contains_key(&g) {
                continue;
            }
            let at = converters.iter().find(|(_, _, at)| grid[at[0]] == g);
            let region = match at.and_then(|(item, _, _)| item.ends[0]) {
                Some(end) => self.level_at(end).region.clone(),
                None => self.levels[0].region.clone(),
            };
            let (key, name) = (key_of(nodes[g].id()), name_of(nodes[g]));
            let b = &mut self.b;
            let id = b.add("DCLine", &format!("{key}:grid"), &format!("DC grid {name}"));
            b.link(&id, "DCLine.Region", &region);
            line_of.insert(g, id);
        }

        let mut written: Vec<[String; 2]> = Vec::new();
        let mut islands: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for (i, e) in nodes.iter().enumerate() {
            let own = container[i].get_or_insert_with(|| line_of[&grid[i]].clone());
            let (key, name) = (key_of(e.id()), name_of(e));
            let b = &mut self.b;
            // The root is the first of its nodes.
            let node = if root[i] == i {
                let node = dc::node(b, &key, name, own);
                islands.entry(grid[i]).or_default().push(node[1].clone());
                node
            } else {
                let id = b.add("DCNode", &key, name);
                let top = written[root[i]][1].clone();
                b.link(&id, "DCNode.DCEquipmentContainer", own);
                b.link(&id, "DCNode.DCTopologicalNode", &top);
                [id, top]
            };
            describe(b, &node[0], e);
            self.ids.insert(e.id().into(), node[0].clone());
            written.push(node);
        }

        for (e, at) in switches {
            let class = match e.get("kind") {
                Some("DISCONNECTOR") => "DCDisconnector",
                _ => "DCBreaker",
            };
            // CGMES has them in converter units only.
            let near = converters
                .iter()
                .position(|(_, _, c)| grid[c[0]] == grid[at[0]]);
            let own = near.map(|k| &units[k]).or(units.first());
            let own = own.unwrap_or(&line_of[&grid[at[0]]]).clone();
            let id = self.b.add(class, &key_of(e.id()), name_of(e));
            self.b.link(&id, "Equipment.EquipmentContainer", &own);
            self.b.flag(&id, "Equipment.inService", true);
            self.b.num(&id, "DCConductingEquipment.ratedUdc", kv[at[0]]);
            // That one is open only its terminals say.
            self.dc_equipment(
                e,
                &id,
                &[
                    (&written[at[0]], !e.is("open")),
                    (&written[at[1]], !e.is("open")),
                ],
            );
        }
        for (e, at) in lines {
            let on = ["connected1", "connected2"].map(|name| e.is(name));
            let of = (key_of(e.id()), name_of(e));
            let ohms = e.or("r", 0.0).max(0.0);
            let own = &line_of[&grid[at[0]]];
            let up = on == [true, true];
            let id = dc::segment(&mut self.b, (&of.0, of.1), own, ohms, kv[at[0]], up);
            self.dc_equipment(
                e,
                &id,
                &[(&written[at[0]], on[0]), (&written[at[1]], on[1])],
            );
        }
        for e in grounds {
            let Some(&at) = e.get("dcNode").and_then(|id| index.get(id)) else {
                self.astray(e);
                continue;
            };
            let on = e.is("connected");
            let own = container[at].clone().unwrap_or_default();
            let of = (key_of(e.id()), name_of(e));
            let id = dc::ground(&mut self.b, (&of.0, of.1), &own, kv[at], on);
            self.b.set_num(&id, "DCGround.r", e.or("r", 0.0));
            self.dc_equipment(e, &id, &[(&written[at], on)]);
        }

        let volts: Vec<Option<f64>> = nodes.iter().map(|e| e.num("v")).collect();
        let states = self.operations(&converters, &grid, &kv, &volts);
        for (((item, source, at), unit), of) in converters.iter().zip(&units).zip(states) {
            self.grid_converter((item, *source), unit, at.map(|i| &written[i]), of);
        }
        if !self.volts.is_empty() {
            for (g, tops) in islands {
                let key = format!("{}:island", key_of(nodes[g].id()));
                let name = format!("DC grid {}", name_of(nodes[g]));
                dc::island(&mut self.b, (&key, &name), &tops);
            }
        }
    }

    /// Leaves out what names a node the file does not have.
    fn astray(&mut self, e: &Element) {
        self.lose(
            e,
            e.row(),
            "element(s) of a DC grid at a node that is not in the file left out",
        );
    }

    fn dc_equipment(&mut self, e: &Element, id: &str, at: &[(&[String; 2], bool)]) {
        let (key, name) = (key_of(e.id()), name_of(e));
        describe(&mut self.b, id, e);
        self.ids.insert(e.id().into(), id.to_string());
        for (k, (node, on)) in at.iter().enumerate() {
            self.call(
                e,
                &format!("CGMES.DCTerminal{}", k + 1),
                &format!("{key}:t{}", k + 1),
            );
            let b = &mut self.b;
            dc::terminal(b, "DCTerminal", (&key, k + 1), (id, name), node, *on);
        }
        self.general(e);
    }

    /// Where each converter works. One that holds the DC voltage takes what the
    /// others of its grid leave, unless the file has its power.
    fn operations(
        &mut self,
        converters: &[(Item, bool, [usize; 2])],
        grid: &[usize],
        kv: &[f64],
        volts: &[Option<f64>],
    ) -> Vec<Operation> {
        let mut found: Vec<(Option<f64>, Operation)> = Vec::new();
        for (item, source, at) in converters {
            let e = item.element;
            let rated = self.kept_rating(e, "CGMES.ratedUdc");
            let rated = rated.unwrap_or(kv[at[0]].max(kv[at[1]]));
            let holds = e.get("controlMode") == Some("V_DC");
            let known = volts[at[0]].zip(volts[at[1]]).map(|(a, b)| (a - b).abs());
            let udc = known
                .or(e.num("targetVdc").map(f64::abs))
                .filter(|v| positive(*v));
            let udc = udc.unwrap_or(rated);
            let solved = e.num("p1").map(|p| p + e.or("p2", 0.0));
            let p = if holds {
                solved
            } else {
                e.num("targetP").or(Some(0.0))
            };
            let q = match source {
                true => reactive_target(e),
                false => 0.0,
            };
            let end = item.ends[0].expect("a converter that is placed");
            let mut of = Operation {
                p: p.unwrap_or(0.0),
                q,
                rated,
                volts: udc,
                amps: e.or("dcI1", 0.0),
                ac_volts: self.volts_at(end),
                base: 1.0,
                idle_loss: e.or("idleLoss", 0.0),
                loss: 0.0,
            };
            work(e, &mut of);
            found.push((p, of));
        }
        let on = |k: usize| converters[k].0.ends[0].is_some_and(|end| end.on);
        for k in 0..found.len() {
            if found[k].0.is_some() {
                continue;
            }
            let same = |j: &usize| grid[converters[*j].2[0]] == grid[converters[k].2[0]];
            let others = (0..found.len()).filter(|j| *j != k && on(*j)).filter(same);
            let left: f64 = others.map(|j| found[j].1.loss - found[j].1.p).sum();
            let (e, of) = (converters[k].0.element, &mut found[k].1);
            of.p = left + of.idle_loss;
            work(e, of);
            self.note(
                "converter(s) that balance their DC grid, with the power the others leave, \
                 without the lines' losses",
            );
        }
        for ((item, source, _), (_, of)) in converters.iter().zip(&mut found) {
            if !source {
                of.q = commutated(of.p, item.element.or("powerFactor", 1.0));
            }
            let base = self.kept_rating(item.element, "CGMES.baseS");
            of.base = base.unwrap_or(of.p.hypot(of.q).max(1.0));
        }
        found.into_iter().map(|(_, of)| of).collect()
    }

    /// A rating of a converter that IIDM has no attribute for, as PowSyBl keeps
    /// it from CGMES.
    fn kept_rating(&mut self, e: &Element, name: &str) -> Option<f64> {
        let value = named(e, name)?.parse().ok().filter(|v| positive(*v))?;
        self.uses(e, name);
        Some(value)
    }

    fn grid_converter(
        &mut self,
        (item, source): (&Item, bool),
        unit: &str,
        nodes: [&[String; 2]; 2],
        of: Operation,
    ) {
        let e = item.element;
        let on = item.ends.iter().flatten().all(|end| end.on);
        let class = ["CsConverter", "VsConverter"][usize::from(source)];
        let id = self.converter(class, item, unit, on);
        let [a, b] = ["dcConnected1", "dcConnected2"].map(|name| e.is(name));
        self.connect_dc(item, &id, [(nodes[0], a), (nodes[1], b)], None, on);
        let on = on && a && b;
        dc::converter_values(&mut self.b, &id, &of, on);
        for name in ["switchingLoss", "resistiveLoss"] {
            if let Some(v) = e.num(name).filter(|v| positive(*v)) {
                self.b.num(&id, &format!("ACDCConverter.{name}"), v);
            }
        }
        let mode = e.get("controlMode").unwrap_or("P_PCC");
        if let Some(kv) = e.num("targetVdc").filter(|v| positive(*v)) {
            self.b.set_num(&id, "ACDCConverter.targetUdc", kv);
        }
        // CGMES has one droop, for any voltage, and as a share of the ratings.
        let slope = e.child("droopCurve").and_then(|curve| {
            let mut segments = curve.all("segment");
            let one = segments.next().filter(|_| segments.next().is_none())?;
            one.num("k").filter(|k| positive(*k))
        });
        let slope = slope.filter(|_| source);
        if let Some(k) = slope {
            let droop = k * of.base / of.rated;
            self.b.num(&id, "VsConverter.droop", droop);
        }
        let follows = mode == "P_PCC_DROOP" && slope.is_some();
        if mode == "P_PCC_DROOP" && !follows {
            self.lose(
                e,
                e.child("droopCurve").map(Element::row).unwrap_or_default(),
                "converter(s) whose power follows the DC voltage by a curve: written as holding \
                 their power",
            );
        }
        let holds = mode == "V_DC";
        let regulation = Regulation::of(e);
        let known = !source || !regulation.on || regulation.mode == "REACTIVE_POWER";
        if source {
            let active = match mode {
                "V_DC" => "udc",
                _ if follows => "pPccAndUdcDroop",
                _ => "pPcc",
            };
            let own = Regulation {
                at: None,
                ..regulation
            };
            self.source(&id, item, &of, active, &own);
        } else {
            let commutated = Commutated {
                rectifies: of.p >= 0.0,
                volts: holds,
                factor: e.or("powerFactor", 1.0),
                amps: of.amps,
                rated: 0.0,
            };
            self.commutated(&id, &commutated);
            if e.get("reactiveModel") == Some("CALCULATED_POWER_FACTOR") {
                self.lose(
                    e,
                    Self::some(e, &["reactiveModel"]),
                    "converter(s) whose power factor follows from their firing: written with the \
                     one the file has",
                );
            }
        }
        let at = e.child("pccTerminal").and_then(terminal_of);
        self.point_of_coupling(&id, e, at.as_ref());
        self.converter_flow(item, (of.p, known.then_some(of.q)), on);
    }
}

/// The reactive power that a source converter is to have, in the direction in
/// which the file counts it. What it regulates goes before its set point without regulation.
fn reactive_target(e: &Element) -> f64 {
    let regulation = Regulation::of(e);
    let held = regulation.on && regulation.mode == "REACTIVE_POWER";
    (regulation.target.filter(|_| held))
        .or(e.first_num(&[
            "reactivePowerSetpoint",
            "reactivePowerSetPoint",
            "localTargetQ",
        ]))
        .unwrap_or(0.0)
}

/// The current and the losses that go with the power of `of`, a converter of a
/// DC grid.
fn work(e: &Element, of: &mut Operation) {
    if e.num("dcI1").is_none() {
        of.amps = (of.p - of.idle_loss) / of.volts * 1e3;
    }
    let amps = of.amps.abs();
    let ohmic = e.or("resistiveLoss", 0.0) * amps * amps / 1e6;
    of.loss = of.idle_loss + e.or("switchingLoss", 0.0) * amps + ohmic;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_loses_in_its_stations_and_its_line() {
        // 100 MW, of which 1 % is lost, over 10 ohm at 100 kV, and 2 % at the end.
        let link = Link::of(100.0, 100.0, 10.0, [0.01, 0.02]);
        assert!((link.amps - 990.0).abs() < 1e-9);
        assert!((link.volts - 90.1).abs() < 1e-9);
        let arrives = 99.0 - 10.0 * 0.99 * 0.99;
        assert!((link.p + arrives * 0.98).abs() < 1e-9);
        assert!((link.losses[1] - arrives * 0.02).abs() < 1e-9);
    }

    #[test]
    fn a_commutated_converter_takes_reactive_power_either_way() {
        assert!((commutated(-80.0, 0.8) - 60.0).abs() < 1e-9);
        assert_eq!(commutated(50.0, 1.0), 0.0);
    }
}
