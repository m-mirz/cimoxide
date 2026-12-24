//! DC grids: their nodes, lines, switches and grounds, and the voltage-source
//! converters that feed them.
//!
//! A converter with one DC connection returns its current through the ground,
//! so it gets one. The DC nodes at a converter are in its `DCConverterUnit`,
//! and all others of a grid in one `DCLine`.
//!
//! PowerFactory counts the power a converter gives to the AC grid and CGMES the
//! one it takes from it. A set point may be of the flow at a cubicle elsewhere,
//! which has a direction of its own and is not in the file: where there is a load
//! flow's result, that is what the converter is set to.

use std::collections::{BTreeMap, HashMap};

use super::map::{End, Map};
use crate::grid::UnionFind;
use crate::psse::dc::{LEAST_LOSS, dc_node, dc_terminal};

/// A converter with its sides, the AC one and the DC ones.
struct Converter {
    object: usize,
    ac: End,
    plus: End,
    minus: Option<End>,
    on: bool,
    /// MW it takes from the AC grid. Unknown for one that balances its DC grid.
    p: Option<f64>,
    losses: f64,
}

/// Which quantities a converter holds, by its `i_acdc`.
#[derive(Clone, Copy)]
struct Mode {
    dc_voltage: bool,
    ac_voltage: bool,
    /// It sets the angle, and takes whatever power that needs.
    angle: bool,
}

fn mode(i_acdc: i64) -> Mode {
    Mode {
        dc_voltage: matches!(i_acdc, 1 | 3 | 6),
        ac_voltage: matches!(i_acdc, 0 | 2 | 4 | 6),
        angle: matches!(i_acdc, 0 | 2),
    }
}

impl Map<'_> {
    fn converters_of(&mut self) -> Vec<Converter> {
        let mut all = Vec::new();
        for class in ["ElmVsc", "ElmVscmono"] {
            for i in self.of(class) {
                let side = |k: i64| self.ends.get(&i).and_then(|s| s.get(&k)).copied();
                let (Some(ac), Some(plus)) = (side(0), side(1)) else {
                    self.note("converter(s) not connected at both the AC and the DC side left out");
                    continue;
                };
                let minus = side(2);
                let dc = [Some(plus), minus];
                if self.dc(ac.point) || dc.iter().flatten().any(|end| !self.dc(end.point)) {
                    self.note(
                        "converter(s) with an AC side at a DC terminal or vice versa left out",
                    );
                    continue;
                }
                let ends: Vec<End> = [Some(ac), Some(plus), minus]
                    .into_iter()
                    .flatten()
                    .collect();
                let on = self.on(i, &ends);
                let o = self.object(i);
                let held = mode(o.int("i_acdc").unwrap_or(0));
                let set = (!held.dc_voltage && !held.angle).then(|| -o.or("psetp", 0.0));
                all.push(Converter {
                    object: i,
                    ac,
                    plus,
                    minus,
                    on,
                    p: o.num("m:P:busac").map(|p| -p).or(set),
                    losses: o.or("Pnold", 0.0) / 1e3,
                });
            }
        }
        all
    }

    pub(super) fn direct_current(&mut self) {
        let mut converters = self.converters_of();
        let points: Vec<usize> = (0..self.points.len()).filter(|&p| self.dc(p)).collect();
        if points.is_empty() {
            return;
        }
        // The grids: by closed and open switches, lines and converters.
        let mut grids = UnionFind::new(self.points.len());
        for j in &self.joints {
            grids.union(j.points[0], j.points[1]);
        }
        let lines = std::mem::take(&mut self.dc_lines);
        for (i, _) in &lines {
            let ends: Vec<usize> = self.ends[i].values().map(|end| end.point).collect();
            grids.union(ends[0], ends[1]);
        }
        for c in &converters {
            if let Some(minus) = c.minus {
                grids.union(c.plus.point, minus.point);
            }
        }
        self.balance(&mut converters, &mut grids);

        // Where each node is.
        let mut container: HashMap<usize, String> = HashMap::new();
        let mut units: Vec<String> = Vec::new();
        for c in &converters {
            let (key, name) = (self.keys[c.object].clone(), self.name(c.object));
            let b = &mut self.b;
            let unit = b.add(
                "DCConverterUnit",
                &format!("{key}:unit"),
                &format!("{name} unit"),
            );
            let at = &self.places[self.points[c.ac.point].term];
            b.link(&unit, "DCConverterUnit.Substation", &at.substation);
            let kind = match c.minus {
                Some(_) => "monopolarMetallicReturn",
                None => "monopolarGroundReturn",
            };
            let kind = format!("DCConverterOperatingModeKind.{kind}");
            b.value(&unit, "DCConverterUnit.operationMode", &kind);
            for end in [Some(c.plus), c.minus].into_iter().flatten() {
                let of = container.entry(self.points[end.point].term);
                of.or_insert_with(|| unit.clone());
            }
            units.push(unit);
        }
        let region = |grid: usize, grids: &mut UnionFind| {
            let of = converters
                .iter()
                .find(|c| grids.find(c.plus.point) == grid)
                .map(|c| self.place(c.ac.point).region.clone());
            of.or_else(|| {
                self.places
                    .iter()
                    .map(|p| p.region.clone())
                    .find(|r| !r.is_empty())
            })
        };
        let mut regions: BTreeMap<usize, Option<String>> = BTreeMap::new();
        for &p in &points {
            let grid = grids.find(p);
            regions
                .entry(grid)
                .or_insert_with(|| region(grid, &mut grids));
        }
        let mut line_of: HashMap<usize, String> = HashMap::new();
        for (&grid, region) in &regions {
            let (key, name) = (&self.points[grid].key, &self.points[grid].name);
            let id = self
                .b
                .add("DCLine", &format!("{key}:grid"), &format!("DC grid {name}"));
            if let Some(region) = region {
                self.b.link(&id, "DCLine.Region", region);
            }
            line_of.insert(grid, id);
        }
        // CGMES has DC switches in converter units only.
        let mut unit_of: HashMap<usize, String> = HashMap::new();
        for (c, unit) in converters.iter().zip(&units) {
            let grid = grids.find(c.plus.point);
            unit_of.entry(grid).or_insert_with(|| unit.clone());
        }
        let switches: Vec<String> = self
            .joints
            .iter()
            .map(|j| {
                let own = container.get(&self.points[j.points[0]].term);
                let grid = grids.find(j.points[0]);
                let of = own.or(unit_of.get(&grid)).or(line_of.get(&grid));
                of.cloned().unwrap_or_default()
            })
            .collect();
        let mut islands: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        let mut topological: HashMap<usize, String> = HashMap::new();
        for &p in &points {
            let grid = grids.find(p);
            let own = container.get(&self.points[p].term);
            let own = own.unwrap_or(&line_of[&grid]).clone();
            container.insert(p, own.clone());
            let root = self.root[p];
            let (key, name) = (format!("{}:cn", self.points[p].key), &self.points[p].name);
            let b = &mut self.b;
            let node = if root == p {
                let [node, tn] = dc_node(b, &key, name, &own);
                islands.entry(grid).or_default().push(tn.clone());
                topological.insert(root, tn);
                node
            } else {
                let node = b.add("DCNode", &key, name);
                b.link(&node, "DCNode.DCEquipmentContainer", &own);
                node
            };
            self.nodes[p] = [node.clone(), String::new()];
            if p < self.terms.len() {
                self.ids.insert(self.terms[p].object, node);
            }
        }
        for &p in &points {
            let tn = topological[&self.root[p]].clone();
            if self.root[p] != p {
                self.b
                    .link(&self.nodes[p][0], "DCNode.DCTopologicalNode", &tn);
            }
            self.nodes[p][1] = tn;
        }

        self.dc_switches(&switches);
        for (i, ohms) in lines {
            let ends = &self.ends[&i];
            let ends: Vec<(i64, End)> = ends.iter().map(|(k, end)| (*k, *end)).take(2).collect();
            let at = grids.find(ends[0].1.point);
            let o = self.object(i);
            let circuits = o.int("nlnum").unwrap_or(1).max(1) as f64;
            let on = self.on(i, &[ends[0].1, ends[1].1]);
            let id = self.b.add("DCLineSegment", &self.keys[i], &self.name(i));
            let kv = self.terms[self.points[ends[0].1.point].term].kv;
            let b = &mut self.b;
            b.link(&id, "Equipment.EquipmentContainer", &line_of[&at]);
            b.flag(&id, "Equipment.inService", on);
            b.num(&id, "DCLineSegment.resistance", ohms / circuits);
            // Only transients need them.
            b.num(&id, "DCLineSegment.inductance", 0.0);
            b.num(&id, "DCLineSegment.capacitance", 0.0);
            b.num(&id, "DCLineSegment.length", o.or("dline", 0.0));
            b.num(&id, "DCConductingEquipment.ratedUdc", kv);
            self.ids.insert(i, id.clone());
            for (seq, (side, end)) in ends.into_iter().enumerate() {
                self.dc_connect((i, &id), "DCTerminal", (side, seq + 1), end, on);
            }
        }
        for (c, unit) in converters.iter().zip(&units) {
            self.converter(c, unit);
        }
        self.dc_grounds(&container);

        for (grid, nodes) in islands {
            let of = &self.points[grid];
            let (key, name) = (
                format!("{}:dc island", of.key),
                format!("DC grid {}", of.name),
            );
            let id = self.b.add("DCTopologicalIsland", &key, &name);
            for tn in nodes {
                self.b
                    .link(&id, "DCTopologicalIsland.DCTopologicalNodes", &tn);
            }
        }
    }

    /// The power of converters that hold their DC grid's voltage: what the
    /// others leave, without the losses in the lines.
    fn balance(&mut self, converters: &mut [Converter], grids: &mut UnionFind) {
        for k in 0..converters.len() {
            if converters[k].p.is_some() {
                continue;
            }
            let own = grids.find(converters[k].plus.point);
            let mut p = 0.0;
            for c in converters.iter().filter(|c| c.on) {
                if grids.find(c.plus.point) == own {
                    p += c.losses - c.p.unwrap_or(0.0);
                }
            }
            converters[k].p = Some(p);
            self.note(
                "converter(s) that balance their DC grid, with the power the others leave, without \
                 the lines' losses",
            );
        }
    }

    fn dc_connect(
        &mut self,
        (i, id): (usize, &str),
        class: &str,
        (side, seq): (i64, usize),
        end: End,
        on: bool,
    ) -> String {
        let (key, name) = (self.keys[i].clone(), self.name(i));
        let node = &self.nodes[end.point];
        let t = dc_terminal(&mut self.b, class, (&key, seq), (id, &name), node, on);
        self.terminals.insert((i, side), t.clone());
        t
    }

    /// `container` has where each of the switches is.
    fn dc_switches(&mut self, container: &[String]) {
        let joints = std::mem::take(&mut self.joints);
        for (j, container) in joints.iter().zip(container) {
            if !self.dc(j.points[0]) {
                continue;
            }
            let i = j.object;
            let class = match self.object(i).text("aUsage") {
                Some("dct") => "DCDisconnector",
                Some("sdc" | "swt") => "DCSwitch",
                _ => "DCBreaker",
            };
            let mut name = self.name(i);
            if self.object(i).class() == "StaSwitch" {
                name = format!("{} {name}", self.points[j.points[1]].name);
            }
            let kv = self.terms[self.points[j.points[0]].term].kv;
            let b = &mut self.b;
            let id = b.add(class, &self.keys[i], &name);
            b.link(&id, "Equipment.EquipmentContainer", container);
            b.flag(&id, "Equipment.inService", true);
            b.num(&id, "DCConductingEquipment.ratedUdc", kv);
            self.ids.insert(i, id.clone());
            for (k, &point) in j.points.iter().enumerate() {
                let end = End { point, cubicle: i };
                // CGMES says of a DC switch that it is open by its terminals only.
                self.dc_connect((i, &id), "DCTerminal", (k as i64, k + 1), end, !j.open);
            }
        }
        self.joints = joints;
    }

    /// Closed grounding switches of DC terminals.
    fn dc_grounds(&mut self, container: &HashMap<usize, String>) {
        for i in self.of("ElmGndswt") {
            let end = self
                .ends
                .get(&i)
                .and_then(|sides| sides.values().next().copied());
            let o = self.object(i);
            let closed = o.is("on_off") && o.is("ciEarthed");
            let Some(end) = end.filter(|end| closed && self.dc(end.point)) else {
                self.note("grounding switch(es) that are open or at an AC terminal left out");
                continue;
            };
            let kv = self.terms[self.points[end.point].term].kv;
            let of = container[&end.point].clone();
            let id = self.ground(&self.keys[i].clone(), &self.name(i), &of, kv, true);
            self.ids.insert(i, id.clone());
            self.dc_connect((i, &id), "DCTerminal", (0, 1), end, true);
        }
    }

    fn ground(&mut self, key: &str, name: &str, container: &str, kv: f64, on: bool) -> String {
        let b = &mut self.b;
        let id = b.add("DCGround", key, name);
        b.link(&id, "Equipment.EquipmentContainer", container);
        b.flag(&id, "Equipment.inService", on);
        b.num(&id, "DCGround.r", 0.0);
        b.num(&id, "DCConductingEquipment.ratedUdc", kv);
        id
    }

    fn converter(&mut self, c: &Converter, unit: &str) {
        let i = c.object;
        let o = self.object(i);
        let (key, name) = (self.keys[i].clone(), self.name(i));
        let on = c.on;
        let kv = self.place(c.ac.point).kv;
        let dc_kv = self.terms[self.points[c.plus.point].term].kv;
        let rated = o.positive("Unomdc").unwrap_or(dc_kv);
        let held = mode(o.int("i_acdc").unwrap_or(0));
        let udc = o.positive("usetpdc").unwrap_or(1.0) * rated;
        let p = c.p.unwrap_or(0.0);
        let q = o
            .num("m:Q:busac")
            .map(|q| -q)
            .unwrap_or(if held.ac_voltage {
                0.0
            } else {
                -o.or("qsetp", 0.0)
            });

        let id = self.equipment(i, "VsConverter", unit, on);
        let t = self.connect((i, &id, &key), (0, 1), c.ac, on);
        let plus = self.dc_connect((i, &id), "ACDCConverterDCTerminal", (1, 2), c.plus, on);
        let minus = match c.minus {
            Some(end) => self.dc_connect((i, &id), "ACDCConverterDCTerminal", (2, 3), end, on),
            None => {
                let (key, name) = (format!("{key}:ground"), format!("{name} ground"));
                let id_ground = self.ground(&key, &name, unit, rated, on);
                let b = &mut self.b;
                let node = dc_node(b, &format!("{key}:node"), &name, unit);
                let of = (id_ground.as_str(), name.as_str());
                dc_terminal(b, "DCTerminal", (&key, 1), of, &node, on);
                let own = self.keys[i].clone();
                let of = (id.as_str(), name.as_str());
                dc_terminal(b, "ACDCConverterDCTerminal", (&own, 3), of, &node, on)
            }
        };
        let b = &mut self.b;
        for (t, polarity) in [(plus, "positive"), (minus, "negative")] {
            let polarity = format!("DCPolarityKind.{polarity}");
            b.value(&t, "ACDCConverterDCTerminal.polarity", &polarity);
        }
        let now = |v: f64| if on { v } else { 0.0 };
        b.num(&id, "ACDCConverter.idleLoss", c.losses.max(LEAST_LOSS));
        for (attr, column) in [
            ("switchingLoss", "swtLossFactor"),
            ("resistiveLoss", "resLossFactor"),
        ] {
            // The first is in kW per A, the second in ohms.
            let k = if attr == "switchingLoss" { 1e-3 } else { 1.0 };
            if let Some(v) = o.positive(column) {
                b.num(&id, &format!("ACDCConverter.{attr}"), v * k);
            }
        }
        let base = (o.positive("Snom").or(o.positive("P_max"))).unwrap_or(p.hypot(q).max(1.0));
        b.num(&id, "ACDCConverter.baseS", base);
        b.num(&id, "ACDCConverter.ratedUdc", rated);
        let range = |low: &str, high: &str| {
            let given = |c: &str| o.num(c).filter(|v| v.abs() < 9999.0);
            given(low).zip(given(high)).filter(|(low, high)| low < high)
        };
        // Of what it gives, and so with its ends changed over.
        let limits = range("Pmin_uc", "Pmax_uc")
            .map(|(low, high)| (-high, -low))
            .or(o.positive("P_max").map(|p| (-p, p)));
        if let Some((low, high)) = limits {
            b.num(&id, "ACDCConverter.minP", low);
            b.num(&id, "ACDCConverter.maxP", high);
        }
        b.num(&id, "ACDCConverter.p", now(p));
        b.num(&id, "ACDCConverter.q", now(q));
        b.num(&id, "ACDCConverter.targetPpcc", p);
        b.num(&id, "ACDCConverter.targetUdc", udc);
        let amps = now((p - c.losses) / udc * 1e3);
        b.num(&id, "ACDCConverter.idc", amps);
        b.num(&id, "ACDCConverter.udc", udc);
        b.num(
            &id,
            "ACDCConverter.poleLossP",
            now(c.losses).max(LEAST_LOSS),
        );
        let vm = self.vm(c.ac.point);
        let b = &mut self.b;
        b.num(&id, "ACDCConverter.uc", vm * kv);
        b.num(&id, "VsConverter.uv", vm * kv);
        b.num(&id, "VsConverter.delta", 0.0);
        let active = match held {
            Mode {
                dc_voltage: true, ..
            } => "udc",
            Mode { angle: true, .. } => "phasePcc",
            _ => "pPcc",
        };
        b.value(
            &id,
            "VsConverter.pPccControl",
            &format!("VsPpccControlKind.{active}"),
        );
        if held.angle {
            b.num(&id, "VsConverter.targetPhasePcc", o.or("phisetp", 0.0));
            self.references.extend(on.then_some(self.root[c.ac.point]));
        }
        let b = &mut self.b;
        let reactive = if held.ac_voltage {
            "voltagePcc"
        } else {
            "reactivePcc"
        };
        b.value(
            &id,
            "VsConverter.qPccControl",
            &format!("VsQpccControlKind.{reactive}"),
        );
        b.num(&id, "VsConverter.targetQpcc", q);
        if held.ac_voltage {
            b.num(&id, "VsConverter.targetUpcc", o.or("usetp", 1.0) * kv);
        }
        let known =
            o.num("m:P:busac").is_some() || (!held.dc_voltage && !held.angle && !held.ac_voltage);
        if known || !on {
            self.sv.flow.push((t, now(p), now(q)));
        }
    }
}
