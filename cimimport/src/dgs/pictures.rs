//! Where things are: the geographic positions as GL, and the single-line
//! diagrams as DL.
//!
//! A diagram's symbols (`IntGrf`) become points on the equipment they show, and
//! the lines from them to the busbars (`IntGrfcon`) points on the equipment's
//! terminals. A busbar is a line on its `ConnectivityNode`. Both programs count
//! upwards, which is what `positive` says of a CGMES diagram.
//!
//! The file draws no switch of a cubicle: they are put on the line, next to
//! the busbar.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::map::{End, Map};
use crate::build::Builder;

/// Half the length of a busbar's symbol of size 1.
const HALF_BUSBAR: f64 = 13.125;

/// The room for a switch on the line to a busbar, where there is as much.
const SWITCH: f64 = 2.0;

type Point = [f64; 2];

fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Cuts `line` where it is `at` long.
fn cut(line: &[Point], at: f64) -> [Vec<Point>; 2] {
    let mut before = vec![line[0]];
    let mut left = at;
    for (k, pair) in line.windows(2).enumerate() {
        let long = distance(pair[0], pair[1]);
        if left <= long && long > 0.0 {
            let part = left / long;
            let point = [0, 1].map(|c| pair[0][c] + part * (pair[1][c] - pair[0][c]));
            before.push(point);
            let mut after = vec![point];
            after.extend(&line[k + 1..]);
            return [before, after];
        }
        left -= long;
        before.push(pair[1]);
    }
    let last = *before.last().expect("a line has points");
    [before, vec![last]]
}

/// Shows `of` in a diagram, at `points`.
fn show(b: &mut Builder, diagram: &(String, String), of: &str, rotation: f64, points: &[Point]) {
    let (id, key) = diagram;
    let key = format!("{key}:{of}");
    let name = b.ds.entries[of]
        .get_str("IdentifiedObject.name")
        .unwrap_or_default()
        .to_string();
    let object = b.add("DiagramObject", &key, &name);
    b.link(&object, "DiagramObject.Diagram", id);
    b.link(&object, "DiagramObject.IdentifiedObject", of);
    b.num(&object, "DiagramObject.rotation", rotation);
    for (k, [x, y]) in points.iter().enumerate() {
        let point = b.add("DiagramObjectPoint", &format!("{key}:{}", k + 1), "");
        b.link(&point, "DiagramObjectPoint.DiagramObject", &object);
        b.int(&point, "DiagramObjectPoint.sequenceNumber", k as i64 + 1);
        b.num(&point, "DiagramObjectPoint.xPosition", *x);
        b.num(&point, "DiagramObjectPoint.yPosition", *y);
    }
}

impl Map<'_> {
    /// Writes the positions. False where the file has none.
    pub(super) fn coordinates(&mut self) -> bool {
        // By substation: the outermost folder with a position, or else the mean
        // of the terminals.
        let mut own: BTreeMap<String, Point> = BTreeMap::new();
        let mut means: BTreeMap<String, Vec<Point>> = BTreeMap::new();
        let position = |i: usize| {
            let o = self.object(i);
            let at = [o.or("GPSlon", 0.0), o.or("GPSlat", 0.0)];
            (at != [0.0; 2]).then_some(at)
        };
        for t in 0..self.terms.len() {
            if self.terms[t].dc {
                continue;
            }
            let i = self.terms[t].object;
            let substation = &self.places[t].substation;
            let folder = self.folders(i).filter(|&f| {
                matches!(
                    self.object(f).class(),
                    "ElmSite" | "ElmSubstat" | "ElmTrfstat"
                )
            });
            if let Some(at) = folder.filter_map(position).last() {
                own.entry(substation.clone()).or_insert(at);
            } else if let Some(at) = position(i) {
                means.entry(substation.clone()).or_default().push(at);
            }
        }
        for (substation, points) in means {
            let n = points.len() as f64;
            let mean = [0, 1].map(|c| points.iter().map(|p| p[c]).sum::<f64>() / n);
            own.entry(substation).or_insert(mean);
        }
        let mut all: Vec<(String, Vec<Point>)> =
            own.into_iter().map(|(id, at)| (id, vec![at])).collect();
        for i in self.of("ElmLne") {
            let Some(id) = self.ids.get(&i) else {
                continue;
            };
            let rows = self.file.matrix(self.object(i), "GPScoords");
            // A cell left empty reads as 0.
            let points: Vec<Point> = rows
                .iter()
                .filter_map(|row| match row[..] {
                    [lat, lon, ..] if lat != 0.0 && lon != 0.0 => Some([lon, lat]),
                    _ => None,
                })
                .collect();
            if points.len() >= 2 {
                all.push((id.clone(), points));
            }
        }
        all.retain(|(_, points)| {
            let earthly = |p: &Point| p[0].abs() <= 180.0 && p[1].abs() <= 90.0;
            points.iter().all(earthly)
        });
        if all.is_empty() {
            return false;
        }
        let b = &mut self.b;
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
        true
    }

    /// Writes the diagrams. False where the file has none.
    pub(super) fn diagrams(&mut self) -> bool {
        let mut wires: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in self.of("IntGrfcon") {
            if let Some(symbol) = self.refer(i, "fold_id", "IntGrf") {
                wires.entry(symbol).or_default().push(i);
            }
        }
        // The switches and nodes of a cubicle, from the busbar on.
        let mut chains: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for j in &self.joints {
            let term = self.points[j.points[1]].term;
            if self.object(j.object).class() == "StaSwitch"
                && let Some(cubicle) = self.refer(j.object, "fold_id", "StaCubic")
            {
                debug_assert_eq!(term, self.points[j.points[0]].term);
                chains
                    .entry(cubicle)
                    .or_default()
                    .push((j.object, j.points[1]));
            }
        }
        let terms: HashMap<usize, usize> = (self.terms.iter().enumerate())
            .map(|(t, term)| (term.object, t))
            .collect();
        let mut diagrams: BTreeMap<usize, (String, String)> = BTreeMap::new();
        let mut shown: HashSet<(usize, String)> = HashSet::new();
        for i in self.of("IntGrf") {
            let o = self.object(i);
            if o.int("iVis") == Some(0) || o.text("pDataObj").is_none() {
                continue;
            }
            let (Some(of), Some(page)) = (
                self.refer(i, "pDataObj", "Elm"),
                self.refer(i, "fold_id", "IntGrfnet"),
            ) else {
                continue;
            };
            let Some(id) = self.ids.get(&of).cloned() else {
                continue;
            };
            let Some(at) = o.num("rCenterX").zip(o.num("rCenterY")) else {
                continue;
            };
            let at = [at.0, at.1];
            let diagram = diagrams.entry(page).or_insert_with(|| {
                let (key, name) = (self.keys[page].clone(), self.name(page));
                let id = self.b.add("Diagram", &key, &name);
                let up = "OrientationKind.positive";
                self.b.value(&id, "Diagram.orientation", up);
                (id, key)
            });
            let diagram = diagram.clone();
            let turned = o.or("iRot", 0.0);
            let term = terms.get(&of).copied();
            let mut put = |map: &mut Self, of: &str, rotation: f64, points: &[Point]| {
                // One object may be in a diagram twice; CGMES could have both, and
                // no reader tells them apart.
                if shown.insert((page, of.to_string())) {
                    show(&mut map.b, &diagram, of, rotation, points);
                }
            };
            if let Some(term) = term {
                let node = self.nodes[term][0].clone();
                if o.text("sSymNam") == Some("TermStrip") {
                    let half = HALF_BUSBAR * o.positive("rSizeX").unwrap_or(1.0);
                    let (sin, cos) = turned.to_radians().sin_cos();
                    let [dx, dy] = [cos * half, sin * half].map(|d| (d * 1e6).round() / 1e6);
                    let line = [[at[0] - dx, at[1] - dy], [at[0] + dx, at[1] + dy]];
                    put(self, &node, 0.0, &line);
                } else {
                    put(self, &node, 0.0, &[at]);
                }
                continue;
            }

            let mut ends: Vec<(i64, Vec<Point>)> = Vec::new();
            for &wire in wires.get(&i).into_iter().flatten() {
                let w = self.object(wire);
                let (x, y) = (w.vector("rX"), w.vector("rY"));
                let mut line: Vec<Point> = x.into_iter().zip(y).map(|(x, y)| [x, y]).collect();
                line.dedup();
                let side = w.int("iDatConNr").unwrap_or(0);
                if line.len() >= 2 && side >= 0 {
                    ends.push((side, line));
                }
            }
            let sides = self.ends.get(&of).cloned().unwrap_or_default();
            let mut inner: Vec<(i64, Vec<Point>)> = Vec::new();
            for (side, line) in ends {
                let Some(end) = sides.get(&side) else {
                    continue;
                };
                let line = self.switches_on(&chains, end, line, &mut put);
                inner.push((side, line));
            }
            // A line is all of its way between the two switches.
            let class = self.object(of).class();
            let both = |k: i64| inner.iter().find(|(side, _)| *side == k).map(|(_, l)| l);
            if class == "ElmLne"
                && let Some((from, to)) = both(0).zip(both(1))
            {
                let mut way: Vec<Point> = from.iter().rev().copied().collect();
                way.extend(to);
                way.dedup();
                if way.len() >= 2 {
                    put(self, &id, 0.0, &way);
                    continue;
                }
            }
            for (side, line) in &inner {
                if let Some(t) = self.terminals.get(&(of, *side)).cloned() {
                    put(self, &t, 0.0, line);
                }
            }
            put(self, &id, turned.rem_euclid(360.0), &[at]);
        }
        !diagrams.is_empty()
    }

    /// Puts the switches of the cubicle at `end` on `line`, which ends at the
    /// busbar, and returns what of it is left for the element.
    fn switches_on(
        &mut self,
        chains: &HashMap<usize, Vec<(usize, usize)>>,
        end: &End,
        mut line: Vec<Point>,
        put: &mut impl FnMut(&mut Self, &str, f64, &[Point]),
    ) -> Vec<Point> {
        let Some(chain) = chains.get(&end.cubicle) else {
            return line;
        };
        let long: f64 = line.windows(2).map(|p| distance(p[0], p[1])).sum();
        // Each has a line to both of its sides, and the element one, too.
        let step = SWITCH.min(long / (2 * chain.len() + 1) as f64);
        line.reverse();
        for &(switch, node) in chain {
            let [mut first, rest] = cut(&line, step);
            // Every wire begins at the equipment.
            first.reverse();
            let [second, rest] = cut(&rest, step);
            line = rest;
            let id = self.ids[&switch].clone();
            put(self, &id, 0.0, &[second[0]]);
            for (side, way) in [(0, &first), (1, &second)] {
                if let Some(t) = self.terminals.get(&(switch, side)).cloned() {
                    put(self, &t, 0.0, way);
                }
            }
            let node = self.nodes[node][0].clone();
            put(self, &node, 0.0, &[line[0]]);
        }
        line.reverse();
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_where_it_is_as_long() {
        let line = [[0.0, 0.0], [3.0, 0.0], [3.0, 4.0]];
        let [before, after] = cut(&line, 5.0);
        assert_eq!(before, [[0.0, 0.0], [3.0, 0.0], [3.0, 2.0]]);
        assert_eq!(after, [[3.0, 2.0], [3.0, 4.0]]);
    }
}
