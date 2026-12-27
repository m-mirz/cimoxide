//! A diagram of the DL profile as drawn: every object on the page where the
//! diagram puts it, substations drawn out (busbars, switches, machines) next to
//! ones that are a symbol, and the lines between them, as control rooms show a
//! grid. The grid's own [`Layout`](crate::grid::Layout) of the same diagram has
//! one node for each substation instead.

use std::collections::{BTreeMap, BTreeSet};

use cimmodel::base::FastMap;
use serde_json::{Map, Value, json};

use crate::Locations;
use crate::grid::{Grid, Model, Place, diagram_flip, points};

type Point = (f64, f64);

/// One diagram.
#[derive(Debug, Default)]
pub struct Page {
    /// As the layout of the same diagram: `dl:` and the diagram's mRID.
    pub id: String,
    pub name: String,
    /// Whether y grows upwards.
    pub flip_y: bool,
    /// How wide a symbol may be, in the diagram's units, to stay clear of the next.
    pub symbol: f64,
    /// Whether names go beside symbols, in columns made for them, rather than below.
    pub beside: bool,
    /// How many substations have equipment or nodes drawn.
    pub substations: usize,
    pub items: Vec<Item>,
}

/// An object drawn, or a text or line that stands for none.
#[derive(Debug, Default)]
pub struct Item {
    pub id: Option<String>,
    /// The `DiagramObject` drawing it; none on a page laid out here.
    pub object: Option<String>,
    pub class: &'static str,
    pub label: String,
    pub kv: Option<f64>,
    /// The substation it is in, by index into the grid's nodes.
    pub substation: Option<usize>,
    pub open: Option<bool>,
    pub in_service: Option<bool>,
    /// The node a terminal joins, or equipment's first one does; and whether a terminal is connected.
    pub node: Option<String>,
    pub connected: Option<bool>,
    /// How many terminals it has.
    pub terminals: usize,
    /// Quarter turns clockwise, on the screen, from a symbol drawn with its first terminal on top.
    pub turn: u8,
    /// How wide its symbol is where its wires leave more room than [`Page::symbol`].
    pub size: Option<f64>,
    /// A line: the terminal its first point is at.
    pub start: Option<String>,
    /// A line or wire: the items its first and its last point are at, by index: they stay there when
    /// those are moved.
    pub ends: [Option<usize>; 2],
    /// One, where its symbol goes; more, a line.
    pub points: Vec<Point>,
}

impl Item {
    fn is_node(&self) -> bool {
        matches!(
            self.class,
            "ConnectivityNode" | "TopologicalNode" | "DCNode" | "DCTopologicalNode"
        )
    }

    fn is_terminal(&self) -> bool {
        self.class.ends_with("Terminal")
    }

    /// Whether wires end on it anywhere along it, as on a busbar.
    fn is_bar(&self) -> bool {
        self.is_node() || self.class == "BusbarSection"
    }

    /// How far `p` is from it as drawn.
    fn off(&self, p: Point) -> f64 {
        let along = |w: &[Point]| {
            let (d, r) = (
                (w[1].0 - w[0].0, w[1].1 - w[0].1),
                (p.0 - w[0].0, p.1 - w[0].1),
            );
            let length = d.0 * d.0 + d.1 * d.1;
            let t = if length > 0.0 {
                ((r.0 * d.0 + r.1 * d.1) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (r.0 - t * d.0).hypot(r.1 - t * d.1)
        };
        match &self.points[..] {
            [q] => distance(p, *q),
            points => points.windows(2).map(along).fold(f64::INFINITY, f64::min),
        }
    }
}

/// The diagrams of the set.
pub fn build(m: &Model<'_>, grid: &Grid) -> Vec<Page> {
    let drawn = points(
        m,
        "DiagramObjectPoint",
        "DiagramObjectPoint.DiagramObject",
        "DiagramObjectPoint.xPosition",
        "DiagramObjectPoint.yPosition",
        "DiagramObjectPoint.sequenceNumber",
    );
    let mut objects: Vec<(&str, Vec<Point>)> = drawn.into_iter().collect();
    objects.sort_unstable_by_key(|(o, _)| *o);
    let mut pages: BTreeMap<&str, Vec<Item>> = BTreeMap::new();
    for (object, points) in objects {
        if let Some(diagram) = m.reference(object, "DiagramObject.Diagram") {
            pages
                .entry(diagram)
                .or_default()
                .push(item(m, grid, object, points));
        }
    }
    pages
        .into_iter()
        .map(|(diagram, mut items)| {
            let substations: BTreeSet<usize> = items
                .iter()
                .filter(|it| it.class != "Substation")
                .filter_map(|it| it.substation)
                .collect();
            // A node in no voltage level (a boundary point, in its line): what is joined there.
            let joined: FastMap<String, f64> = (items.iter())
                .filter_map(|it| Some((it.node.clone()?, it.kv?)))
                .collect();
            for it in items.iter_mut().filter(|it| it.kv.is_none()) {
                it.kv = it.id.as_ref().and_then(|id| joined.get(id)).copied();
            }
            let (flip_y, name) = diagram_flip(m, diagram);
            let mut page = Page {
                id: format!("dl:{diagram}"),
                name,
                flip_y,
                substations: substations.len(),
                items,
                ..Default::default()
            };
            let terminals = |id: &str| m.terminals.get(id).cloned().unwrap_or_default();
            finish(&mut page, terminals, |t| m.terminal_node(t));
            page
        })
        .collect()
}

fn item(m: &Model<'_>, grid: &Grid, object: &str, points: Vec<Point>) -> Item {
    let Some(id) = m.reference(object, "DiagramObject.IdentifiedObject") else {
        return Item {
            object: Some(object.to_string()),
            label: m
                .text(object, "TextDiagramObject.text")
                .unwrap_or_default()
                .to_string(),
            points,
            ..Default::default()
        };
    };
    let class = m.class(id).unwrap_or_default();
    let substation = match grid.place(id) {
        Some(Place::Node(n)) if grid.nodes[n].kind == "Substation" => Some(n),
        _ => None,
    };
    // A terminal is drawn as the wire from its equipment to its node.
    let equipment = m
        .reference(id, "Terminal.ConductingEquipment")
        .or_else(|| m.reference(id, "DCTerminal.DCConductingEquipment"))
        .or_else(|| m.reference(id, "ACDCConverterDCTerminal.DCConductingEquipment"));
    let node = m
        .terminal_node(id)
        .or_else(|| m.reference(id, "DCBaseTerminal.DCNode"));
    Item {
        id: Some(id.to_string()),
        object: Some(object.to_string()),
        class,
        label: m.name(equipment.unwrap_or(id)),
        kv: node
            .and_then(|n| voltage(m, n))
            .or_else(|| voltage(m, equipment.unwrap_or(id)))
            // A substation's highest.
            .or_else(|| match class {
                "Substation" => grid.nodes[substation?].kv.first().copied(),
                _ => None,
            }),
        substation,
        open: m
            .flag(id, "Switch.open")
            .or_else(|| m.flag(id, "Switch.normalOpen")),
        in_service: m.flag(id, "Equipment.inService"),
        node: node
            .or_else(|| m.terminal_node(m.terminals.get(id)?.first()?))
            .map(str::to_string),
        connected: m.flag(id, "ACDCTerminal.connected"),
        terminals: m.terminals.get(id).map_or(0, Vec::len),
        points,
        ..Default::default()
    }
}

/// The nominal voltage of equipment or a node; none for a transformer, which has several.
fn voltage(m: &Model<'_>, id: &str) -> Option<f64> {
    if m.class(id) == Some("PowerTransformer") {
        return None;
    }
    let level = || {
        let container = m
            .reference(id, "Equipment.EquipmentContainer")
            .or_else(|| m.node_container(id))?;
        m.reference(m.voltage_level(container)?, "VoltageLevel.BaseVoltage")
    };
    let base = m
        .reference(id, "ConductingEquipment.BaseVoltage")
        .or_else(|| m.reference(id, "TopologicalNode.BaseVoltage"))
        .or_else(level)?;
    m.number(base, "BaseVoltage.nominalVoltage")
}

fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Sizes a page's symbols, if it does not say how wide they are, turns them, and finds what its
/// lines end at, once its items are placed.
pub(crate) fn finish<'a>(
    page: &mut Page,
    terminals: impl Fn(&str) -> Vec<&'a str>,
    node: impl Fn(&str) -> Option<&'a str>,
) {
    if page.symbol == 0.0 {
        page.symbol = symbol(&page.items);
    }
    attach(&mut page.items, &terminals, &node);
    orient(&mut page.items, page.flip_y, page.symbol, terminals, node);
}

/// Finds what each line and wire ends at, by how the grid is connected, not by what happens to be
/// drawn nearby: a terminal's wire at its equipment and its node, a line at its terminals' wires,
/// or their nodes where these are not drawn.
fn attach<'a>(
    items: &mut [Item],
    terminals: &impl Fn(&str) -> Vec<&'a str>,
    node: &impl Fn(&str) -> Option<&'a str>,
) {
    // Terminal → its equipment's items; terminal → its wires; node → what draws it.
    let mut owners: FastMap<&str, Vec<usize>> = FastMap::default();
    let mut wires: FastMap<&str, Vec<usize>> = FastMap::default();
    let mut nodes: FastMap<&str, Vec<usize>> = FastMap::default();
    for (i, it) in items.iter().enumerate() {
        let Some(id) = it.id.as_deref() else { continue };
        if it.is_terminal() {
            wires.entry(id).or_default().push(i);
            continue;
        }
        for t in terminals(id) {
            owners.entry(t).or_default().push(i);
        }
        if it.is_node() {
            nodes.entry(id).or_default().push(i);
        } else if let Some(n) = it.node.as_deref().filter(|_| it.is_bar()) {
            nodes.entry(n).or_default().push(i);
        }
    }
    let of = |map: &FastMap<&str, Vec<usize>>, id: &str| map.get(id).cloned().unwrap_or_default();
    let ends: Vec<(usize, [Option<usize>; 2])> = (items.iter().enumerate())
        .filter(|(_, it)| it.is_terminal() || it.points.len() > 1)
        .filter(|(_, it)| !it.is_bar() && it.class != "Substation")
        .filter_map(|(i, it)| {
            let id = it.id.as_deref()?;
            let at: Vec<Vec<usize>> = if it.is_terminal() {
                let node = it.node.as_deref().map(|n| of(&nodes, n));
                vec![of(&owners, id), node.unwrap_or_default()]
            } else {
                let end = |t: &str| match wires.get(t) {
                    Some(w) => w.clone(),
                    None => node(t).map(|n| of(&nodes, n)).unwrap_or_default(),
                };
                terminals(id).into_iter().map(end).collect()
            };
            let (first, last) = (it.points[0], it.points[it.points.len() - 1]);
            let nearest = |k: usize, p: Point| {
                (at[k].iter())
                    .map(|&j| (items[j].off(p), j))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
            };
            let some: Vec<usize> = (0..at.len()).filter(|&k| !at[k].is_empty()).collect();
            // The two different ends that are nearest to the line's; if one is drawn, the nearer.
            let pairs = some
                .iter()
                .flat_map(|&a| some.iter().map(move |&b| (a, b)))
                .filter(|(a, b)| a != b)
                .filter_map(|(a, b)| Some((nearest(a, first)?, nearest(b, last)?)))
                .min_by(|x, y| (x.0.0 + x.1.0).total_cmp(&(y.0.0 + y.1.0)));
            Some((
                i,
                match (pairs, &some[..]) {
                    (Some((a, b)), _) => [Some(a.1), Some(b.1)],
                    (None, &[k]) => {
                        let (a, b) = (nearest(k, first)?, nearest(k, last)?);
                        if a.0 <= b.0 {
                            [Some(a.1), None]
                        } else {
                            [None, Some(b.1)]
                        }
                    }
                    _ => [None, None],
                },
            ))
        })
        .collect();
    for (i, e) in ends {
        items[i].ends = e;
    }
}

/// Turns each symbol to its first terminal's wire, makes it as wide as its wires stop short of it,
/// and finds which terminal each line starts at.
/// The wires say it rather than `DiagramObject.rotation`, which exporters often leave at zero, and
/// which counts from a symbol nobody but the exporter knows.
///
/// `terminals`: equipment's, in order; `node`: the one a terminal joins.
fn orient<'a>(
    items: &mut [Item],
    flip_y: bool,
    symbol: f64,
    terminals: impl Fn(&str) -> Vec<&'a str>,
    node: impl Fn(&str) -> Option<&'a str>,
) {
    // Where each object is drawn: a node, or a terminal's wire.
    let mut at: FastMap<String, Vec<Point>> = FastMap::default();
    for it in items.iter().filter(|it| it.is_node() || it.is_terminal()) {
        if let Some(id) = &it.id {
            at.entry(id.clone()).or_default().extend(&it.points);
        }
    }
    for it in items.iter_mut() {
        let terminals = it.id.as_deref().map(&terminals).unwrap_or_default();
        if terminals.is_empty() {
            continue;
        }
        let near = |t: &str, p: Point| {
            let on = at
                .get(t)
                .or_else(|| at.get(node(t)?))?
                .iter()
                .map(|q| distance(p, *q));
            on.reduce(f64::min)
        };
        match it.points[..] {
            [p] => {
                let gap = terminals
                    .iter()
                    .filter_map(|t| at.get(*t)?.iter().map(|q| distance(p, *q)).reduce(f64::min))
                    .reduce(f64::min);
                // No more than so much: a wire may just be missing.
                it.size = gap
                    .map(|r| (2.0 * r).min(2.5 * symbol))
                    .filter(|s| *s > symbol);
                // Where the first wire drawn leads from it.
                let Some(to) = terminals.iter().find_map(|t| {
                    let wire = at.get(*t)?;
                    let far = |q: &&Point| distance(p, **q) > 1e-9;
                    match distance(p, wire[0]) <= distance(p, wire[wire.len() - 1]) {
                        true => wire.iter().find(far),
                        false => wire.iter().rev().find(far),
                    }
                }) else {
                    continue;
                };
                let (dx, dy) = (to.0 - p.0, to.1 - p.1);
                let down = if flip_y { -dy } else { dy };
                it.turn = match (dx.abs() > down.abs(), dx > 0.0, down > 0.0) {
                    (true, true, _) => 1,
                    (true, false, _) => 3,
                    (false, _, true) => 2,
                    (false, _, false) => 0,
                };
            }
            [first, .., last] if terminals.len() == 2 => {
                let (a, b) = (terminals[0], terminals[1]);
                let sum = |x: Option<f64>, y: Option<f64>| Some(x? + y?);
                let along = sum(near(a, first), near(b, last));
                let against = sum(near(b, first), near(a, last));
                if let Some((along, against)) = along.zip(against) {
                    it.start = Some(if along <= against { a } else { b }.to_string());
                }
            }
            _ => {}
        }
    }
}

/// The room symbols have: most of the distance to the nearest other one, where they are close.
fn symbol(items: &[Item]) -> f64 {
    let mut at: Vec<Point> = items
        .iter()
        .filter(|it| it.points.len() == 1 && it.id.is_some() && !it.is_node() && !it.is_terminal())
        .map(|it| it.points[0])
        .collect();
    at.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut nearest: Vec<f64> = (0..at.len())
        .filter_map(|i| {
            let mut best = f64::INFINITY;
            for step in [1isize, -1] {
                let mut j = i as isize + step;
                while let Some(q) = usize::try_from(j).ok().and_then(|j| at.get(j)) {
                    if (q.0 - at[i].0).abs() >= best {
                        break;
                    }
                    let d = distance(at[i], *q);
                    // The same place: drawn twice.
                    if d > 1e-9 {
                        best = best.min(d);
                    }
                    j += step;
                }
            }
            best.is_finite().then_some(best)
        })
        .collect();
    nearest.sort_by(f64::total_cmp);
    let all = || items.iter().flat_map(|it| &it.points);
    let span = |of: fn(&Point) -> f64| {
        let (lo, hi) = all().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(of(p)), hi.max(of(p)))
        });
        hi - lo
    };
    let most = span(|p| p.0).max(span(|p| p.1)).max(1e-9) / 30.0;
    nearest
        .get(nearest.len() / 4)
        .map_or(most, |d| (0.8 * d).min(most))
}

impl Page {
    /// The page for a view; `grid` is the one it was built with.
    pub fn json(&self, grid: &Grid, set: &impl Locations) -> Value {
        let items: Vec<Value> = self
            .items
            .iter()
            .map(|it| {
                // Thousands of them: what an item has not is left out.
                let mut o = Map::new();
                let mut put = |key: &str, value: Value| {
                    if !value.is_null() {
                        o.insert(key.to_string(), value);
                    }
                };
                put("id", json!(it.id));
                put("object", json!(it.object));
                if it.ends != [None, None] {
                    put("ends", json!(it.ends));
                }
                put("class", json!(it.class));
                put("label", json!(it.label));
                put("kV", json!(it.kv));
                put(
                    "substation",
                    it.substation
                        .map_or(Value::Null, |n| json!(grid.nodes[n].id)),
                );
                put("open", json!(it.open));
                put("inService", json!(it.in_service));
                put("node", json!(it.node));
                put("connected", json!(it.connected));
                put("terminals", json!(it.terminals));
                put("turn", json!(it.turn));
                put("size", json!(it.size));
                put("start", json!(it.start));
                put("points", json!(it.points));
                put(
                    "location",
                    it.id.as_deref().map_or(Value::Null, |id| set.location(id)),
                );
                Value::Object(o)
            })
            .collect();
        json!({ "id": self.id, "name": self.name, "flipY": self.flip_y, "symbol": self.symbol, "beside": self.beside, "items": items })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use cimmodel::CimDataset;

    use super::*;

    fn pages(dir: &str) -> Vec<(Page, Value)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/CGMES-Test-Configurations/v3.0/MicroGrid")
            .join(dir);
        let files = crate::testing::collect(&dir);
        let set = crate::testing::validate(&files);
        let datasets: Vec<CimDataset> = files
            .iter()
            .map(|(_, t)| CimDataset::decode_str(t).unwrap())
            .collect();
        build(&Model::new(&datasets), &set.grid)
            .into_iter()
            .map(|p| {
                let json = p.json(&set.grid, &set);
                (p, json)
            })
            .collect()
    }

    #[test]
    fn wires_are_at_what_their_terminals_join() {
        for dir in [
            "MicroGrid-Type1/MicroGrid-Type1-Merged",
            "../MiniGrid/MiniGrid-Merged",
        ] {
            let pages = pages(dir);
            let (page, _) = (pages.iter()).max_by_key(|(p, _)| p.substations).unwrap();
            for it in page.items.iter().filter(|it| it.is_terminal()) {
                let ends: Vec<&Item> = (it.ends.iter().flatten())
                    .map(|&i| &page.items[i])
                    .collect();
                // The end at the node, the other at the equipment, which names the wire; if drawn.
                let drawn = |of: &dyn Fn(&Item) -> bool| page.items.iter().any(of);
                let node = |o: &Item| o.is_node() && o.id == it.node;
                let own = |o: &Item| !o.is_terminal() && !o.is_node() && o.label == it.label;
                assert_eq!(
                    (ends.iter().any(|o| o.is_bar()), ends.iter().any(|o| own(o))),
                    (drawn(&node), drawn(&own)),
                    "{dir}: {} at {ends:?}",
                    it.label
                );
            }
            for it in page.items.iter().filter(|it| it.class == "ACLineSegment") {
                let joined = |e: Option<usize>| {
                    e.is_some_and(|i| page.items[i].node.is_some() || page.items[i].is_node())
                };
                assert!(it.ends.iter().all(|e| joined(*e)), "{dir}: {}", it.label);
            }
        }
    }

    #[test]
    fn a_page_draws_every_object_of_its_diagram() {
        let pages = pages("MicroGrid-Type1/MicroGrid-Type1-Merged");
        let mut drawn: Vec<(&str, usize)> = pages
            .iter()
            .map(|(p, _)| (p.name.as_str(), p.substations))
            .collect();
        drawn.sort();
        assert_eq!(
            drawn,
            [
                ("Diagram: Assembled", 3),
                ("Diagram: MAS BE", 2),
                ("Diagram: MAS NL", 1)
            ]
        );
        let (page, json) = &pages
            .iter()
            .find(|(p, _)| p.name == "Diagram: Assembled")
            .unwrap();
        let count = |class: &str| page.items.iter().filter(|it| it.class == class).count();
        assert_eq!(
            (count("Breaker"), count("ACLineSegment"), count("Terminal")),
            (26, 12, 94)
        );
        assert_eq!(json["items"].as_array().unwrap().len(), page.items.len());
        for it in &page.items {
            assert!(!it.points.is_empty());
            // A transformer joins voltages.
            assert_eq!(
                it.kv.is_none(),
                it.class == "PowerTransformer",
                "{} {}",
                it.class,
                it.label
            );
        }
        // Each line knows which end is which: its flows are by terminal.
        assert!(
            page.items
                .iter()
                .filter(|it| it.class == "ACLineSegment" && it.points.len() > 1)
                .all(|it| it.start.is_some())
        );
        assert!(page.symbol > 0.0);
        // Wires stop short of a transformer's circles; the drawing's loads are at a wire's end.
        let size = |class: &str| page.items.iter().find(|it| it.class == class).unwrap().size;
        assert!(size("PowerTransformer").is_some_and(|s| s > page.symbol));
    }

    fn at(class: &'static str, points: &[Point]) -> Item {
        Item {
            id: Some("x".into()),
            class,
            points: points.to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn symbols_have_the_room_between_them() {
        let mut items: Vec<Item> = (0..10)
            .map(|i| at("Breaker", &[(10.0 * i as f64, 0.0)]))
            .collect();
        items.push(at("Breaker", &[(0.0, 1000.0)]));
        // Drawn twice in one place, and a node beside it: neither is in the way.
        items.push(at("Breaker", &[(0.0, 0.0)]));
        items.push(at("ConnectivityNode", &[(1.0, 0.0)]));
        assert_eq!(symbol(&items), 8.0);
        assert!(symbol(&[at("ACLineSegment", &[(0.0, 0.0), (300.0, 0.0)])]) > 0.0);
    }
}
