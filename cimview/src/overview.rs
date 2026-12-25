//! A page nobody drew: the whole grid with every substation drawn out, laid
//! out automatically. Each substation is its single-line diagram
//! ([`crate::single_line`]) in a frame, where the grid's schematic
//! ([`crate::schematic`]) has its box; the lines run between them.
//!
//! The schematic's lattice becomes a table: a column as wide as its widest
//! substation, a row as high as its highest, so that none overlap and each
//! stays left of, right of, above or below the others as in the schematic.
//! Lines run horizontally and vertically in the channels between columns and
//! rows, each on a track of its own, and a channel is as wide as its tracks.
//! A line leaves its substation straight down its own column; or straight up,
//! its bay turned over above the busbars, where it hangs from the highest
//! voltage level and the line goes to a substation above.
//!
//! Positions are in pixels, as the single-line diagrams' are.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::grid::{Grid, Inside, Layout};
use crate::page::{Item, Page, finish};
use crate::single_line::{SYMBOL, buses, single_line};

type Point = (f64, f64);

/// Between a substation's frame and what it holds; its name is above that.
const PAD: f64 = 22.0;
/// Between tracks, and between the outer ones and the frames.
const TRACK: f64 = 9.0;
const MARGIN: f64 = 16.0;
/// Between the lines on a node that no substation holds.
const PORT: f64 = 12.0;

/// One end of an edge at its node.
#[derive(Clone, Copy, Default)]
struct Port {
    /// Where the line starts, from the box's corner.
    at: Point,
    up: bool,
}

/// A node's drawing, from its corner.
#[derive(Default)]
struct Block {
    size: Point,
    layout: Layout,
    /// By edge.
    ports: HashMap<usize, Port>,
}

/// Lines side by side in a channel: each on the first track free along its stretch.
#[derive(Default)]
struct Channel {
    tracks: Vec<Vec<(f64, f64)>>,
}

impl Channel {
    fn add(&mut self, a: f64, b: f64) -> usize {
        let (lo, hi) = (a.min(b), a.max(b));
        let free = |t: &Vec<(f64, f64)>| t.iter().all(|&(l, h)| hi < l || h < lo);
        let k = self.tracks.iter().position(free).unwrap_or_else(|| {
            self.tracks.push(Vec::new());
            self.tracks.len() - 1
        });
        self.tracks[k].push((lo, hi));
        k
    }

    fn width(&self) -> f64 {
        2.0 * MARGIN + TRACK * self.tracks.len().saturating_sub(1) as f64
    }

    fn at(track: usize) -> f64 {
        MARGIN + TRACK * track as f64
    }
}

/// The page's width to its height, about.
const ASPECT: f64 = 1.4;

/// Each node's column and row, and what is drawn there.
struct Table {
    cell: Vec<(usize, usize)>,
    blocks: Vec<Block>,
    widths: Vec<f64>,
    heights: Vec<f64>,
}

impl Table {
    /// The nodes at `pos` (as [`crate::schematic`] has them) in the columns and rows of a lattice
    /// that hold any.
    fn new(grid: &Grid, pos: &[Point], edges: &[(usize, usize)]) -> Self {
        let at = crate::schematic::snap(pos, edges);
        let rank = |of: fn(&(i64, i64)) -> i64| -> BTreeMap<i64, usize> {
            let used: BTreeSet<i64> = at.iter().map(of).collect();
            used.into_iter().enumerate().map(|(i, k)| (k, i)).collect()
        };
        let (columns, rows) = (rank(|p| p.0), rank(|p| p.1));
        let cell: Vec<(usize, usize)> = at.iter().map(|p| (columns[&p.0], rows[&p.1])).collect();
        let mut ends: Vec<Vec<(usize, bool)>> = vec![Vec::new(); pos.len()];
        for (e, &(a, b)) in edges.iter().enumerate() {
            if a != b {
                ends[a].push((e, cell[b].1 < cell[a].1));
                ends[b].push((e, cell[a].1 < cell[b].1));
            }
        }
        let blocks: Vec<Block> = (0..pos.len())
            .map(|n| match grid.inside.get(&n) {
                Some(inside) if !inside.items.is_empty() => drawn_out(grid, inside, &ends[n]),
                _ => point(&ends[n]),
            })
            .collect();
        let mut widths = vec![0.0f64; columns.len()];
        let mut heights = vec![0.0f64; rows.len()];
        for (b, &(c, r)) in blocks.iter().zip(&cell) {
            widths[c] = widths[c].max(b.size.0 + shift(r));
            heights[r] = heights[r].max(b.size.1);
        }
        Self {
            cell,
            blocks,
            widths,
            heights,
        }
    }

    /// Its width to its height, as wide as channels are at least.
    fn aspect(&self) -> f64 {
        let along = |sizes: &[f64]| sizes.iter().map(|s| s + 2.0 * MARGIN).sum::<f64>().max(1.0);
        along(&self.widths) / along(&self.heights)
    }
}

/// How many substations the page would draw out.
pub fn substations(grid: &Grid) -> usize {
    grid.inside.values().filter(|i| !i.items.is_empty()).count()
}

/// The page, by the id of the grid's automatic layout; `None` for a grid without one.
pub fn page(grid: &Grid) -> Option<Page> {
    let auto = grid.auto.as_ref()?;
    let mut pos: Vec<Point> = (0..grid.nodes.len())
        .map(|n| auto.nodes.get(&n).copied().unwrap_or_default())
        .collect();
    let edges: Vec<(usize, usize)> = grid.edges.iter().map(|e| (e.source, e.target)).collect();
    // Substations are wider than high: the lattice is given fewer columns and more rows, until the
    // page is about as wide as a screen.
    let mut table = Table::new(grid, &pos, &edges);
    for _ in 0..4 {
        let stretch = (table.aspect() / ASPECT).sqrt();
        if (0.9..1.1).contains(&stretch) {
            break;
        }
        for p in &mut pos {
            *p = (p.0 / stretch, p.1 * stretch);
        }
        let next = Table::new(grid, &pos, &edges);
        if (next.aspect() / ASPECT).ln().abs() >= (table.aspect() / ASPECT).ln().abs() {
            break;
        }
        table = next;
    }
    let Table {
        cell,
        blocks,
        widths,
        heights,
    } = table;

    // Channel k runs before column (or row) k. Upright stretches first: they widen the columns'
    // channels, which the level ones run across.
    let level = |n: usize, p: Port| cell[n].1 + usize::from(!p.up);
    let mut upright: Vec<Channel> = (0..=widths.len()).map(|_| Channel::default()).collect();
    let mut via: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut order: Vec<usize> = (0..grid.edges.len())
        .filter(|&e| grid.edges[e].source != grid.edges[e].target)
        .collect();
    let far = |e: &usize| {
        let (a, b) = (cell[grid.edges[*e].source], cell[grid.edges[*e].target]);
        a.0.abs_diff(b.0) + a.1.abs_diff(b.1)
    };
    order.sort_by_key(|e| (far(e), *e));
    for &e in &order {
        let edge = &grid.edges[e];
        let (a, b) = (edge.source, edge.target);
        let (la, lb) = (level(a, blocks[a].ports[&e]), level(b, blocks[b].ports[&e]));
        if la == lb {
            continue;
        }
        // Any channel between the two columns is on the way: the emptiest.
        let (ca, cb) = (cell[a].0, cell[b].0);
        let (lo, hi) = if ca == cb {
            (ca, ca + 1)
        } else {
            (ca.min(cb) + 1, ca.max(cb))
        };
        let k = (lo..=hi)
            .min_by_key(|&k| upright[k].tracks.len())
            .unwrap_or(lo);
        via.insert(e, (k, upright[k].add(la as f64, lb as f64)));
    }
    let (left, channel_x) = offsets(&widths, &upright);
    let corner_x = |n: usize| {
        let (c, r) = cell[n];
        left[c] + (widths[c] - shift(r) - blocks[n].size.0) / 2.0 + shift(r)
    };

    // The level stretches.
    let mut across: Vec<Channel> = (0..=heights.len()).map(|_| Channel::default()).collect();
    let mut tracks: HashMap<usize, (usize, usize)> = HashMap::new();
    let x_of = |n: usize, e: usize| corner_x(n) + blocks[n].ports[&e].at.0;
    for &e in &order {
        let (a, b) = (grid.edges[e].source, grid.edges[e].target);
        let (la, lb) = (level(a, blocks[a].ports[&e]), level(b, blocks[b].ports[&e]));
        let (xa, xb) = (x_of(a, e), x_of(b, e));
        let pair = match via.get(&e) {
            None => {
                let t = across[la].add(xa, xb);
                (t, t)
            }
            Some(&(k, t)) => {
                let x = channel_x[k] + Channel::at(t);
                (across[la].add(xa, x), across[lb].add(x, xb))
            }
        };
        tracks.insert(e, pair);
    }
    let (top, channel_y) = offsets(&heights, &across);

    let mut items = Vec::new();
    let mut terminals: HashMap<String, Vec<String>> = HashMap::new();
    let mut joins: HashMap<String, String> = HashMap::new();
    let corner = |n: usize| {
        let r = cell[n].1;
        (corner_x(n), top[r] + (heights[r] - blocks[n].size.1) / 2.0)
    };
    // The frames first: everything else is on top.
    for (n, node) in grid.nodes.iter().enumerate() {
        let (x, y) = corner(n);
        let (w, h) = blocks[n].size;
        let inside = grid
            .inside
            .get(&n)
            .filter(|_| !blocks[n].layout.nodes.is_empty());
        let points = match (inside, node.kind) {
            (Some(_), _) => vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)],
            (None, "Substation") => vec![(x + w / 2.0, y + h / 2.0)],
            // A boundary point: a bar its lines end on.
            _ if w > 0.0 => vec![(x, y), (x + w, y)],
            _ => vec![(x, y)],
        };
        items.push(Item {
            id: Some(node.id.clone()),
            class: node.kind,
            label: node.label.clone(),
            kv: node.kv.first().copied(),
            substation: (node.kind == "Substation").then_some(n),
            points,
            ..Default::default()
        });
        if let Some(inside) = inside {
            let at = |p: &Point| (x + p.0, y + p.1);
            contents(
                grid,
                n,
                inside,
                &blocks[n].layout,
                at,
                &mut items,
                &mut terminals,
                &mut joins,
            );
        }
    }
    for &e in &order {
        let edge = &grid.edges[e];
        let (a, b) = (edge.source, edge.target);
        let (pa, pb) = (blocks[a].ports[&e], blocks[b].ports[&e]);
        let ((ax, ay), (bx, by)) = (corner(a), corner(b));
        let start = (ax + pa.at.0, ay + pa.at.1);
        let end = (bx + pb.at.0, by + pb.at.1);
        let (ta, tb) = tracks[&e];
        let ya = channel_y[level(a, pa)] + Channel::at(ta);
        let yb = channel_y[level(b, pb)] + Channel::at(tb);
        let mut points = vec![start, (start.0, ya)];
        if let Some(&(k, t)) = via.get(&e) {
            let x = channel_x[k] + Channel::at(t);
            points.extend([(x, ya), (x, yb)]);
        }
        points.extend([(end.0, yb), end]);
        points.dedup();
        items.push(Item {
            id: Some(edge.id.split('#').next().unwrap_or(&edge.id).to_string()),
            class: edge.class,
            label: edge.label.clone(),
            kv: edge.kv,
            points,
            ..Default::default()
        });
    }
    let mut page = Page {
        id: "auto".into(),
        name: "Automatic".into(),
        substations: substations(grid),
        beside: true,
        symbol: SYMBOL,
        items,
        ..Default::default()
    };
    finish(
        &mut page,
        |id| {
            terminals
                .get(id)
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect()
        },
        |t| joins.get(t).map(String::as_str),
    );
    Some(page)
}

/// How far aside a row's boxes stand, so that columns of alike substations, one above the other,
/// do not send their lines down and up on one another.
fn shift(row: usize) -> f64 {
    (row * 5 % 35) as f64
}

/// Where each column (or row) starts, and each channel before one, and the last after all.
fn offsets(sizes: &[f64], channels: &[Channel]) -> (Vec<f64>, Vec<f64>) {
    let (mut starts, mut lanes) = (Vec::new(), Vec::new());
    let mut at = 0.0;
    for (k, channel) in channels.iter().enumerate() {
        lanes.push(at);
        at += channel.width();
        if let Some(size) = sizes.get(k) {
            starts.push(at);
            at += size;
        }
    }
    (starts, lanes)
}

/// A node with nothing to draw inside: a bar as long as its lines need, side by side.
fn point(ends: &[(usize, bool)]) -> Block {
    let ports = ends
        .iter()
        .enumerate()
        .map(|(i, &(e, up))| {
            let at = (PORT * i as f64, 0.0);
            (e, Port { at, up })
        })
        .collect();
    Block {
        size: (PORT * ends.len().saturating_sub(1) as f64, 0.0),
        ports,
        ..Default::default()
    }
}

/// A substation's single-line diagram, the bays of lines going up turned over where they can be.
fn drawn_out(grid: &Grid, inside: &Inside, ends: &[(usize, bool)]) -> Block {
    let mut layout = single_line(inside);
    let item_of: HashMap<&str, usize> = (inside.items.iter().enumerate())
        .map(|(i, it)| (it.id.as_str(), i))
        .collect();
    let item = |e: usize| {
        let id = grid.edges[e].id.as_str();
        item_of.get(id.split('#').next().unwrap_or(id)).copied()
    };
    let up: BTreeSet<usize> = (ends.iter().filter(|(_, up)| *up))
        .filter_map(|&(e, _)| item(e))
        .collect();
    let turned = turn_over(inside, &mut layout, &up);

    // Its extent: what is placed, busbars to their ends, and room for the names beside the last column.
    let (mut lo, mut hi) = (
        (f64::INFINITY, f64::INFINITY),
        (f64::NEG_INFINITY, f64::NEG_INFINITY),
    );
    let mut cover = |x: f64, y: f64| {
        lo = (lo.0.min(x), lo.1.min(y));
        hi = (hi.0.max(x), hi.1.max(y));
    };
    for (i, &(x, y)) in &layout.nodes {
        let (w, h) = layout.sizes.get(i).copied().unwrap_or_default();
        cover(x - w / 2.0, y - h / 2.0);
        cover(x + w / 2.0, y + h / 2.0);
    }
    for &(x, y) in layout.edges.values().flatten() {
        cover(x, y);
    }
    let by = (PAD - lo.0, PAD - lo.1);
    for p in layout
        .nodes
        .values_mut()
        .chain(layout.edges.values_mut().flatten())
    {
        *p = (p.0 + by.0, p.1 + by.1);
    }
    let size = (hi.0 - lo.0 + 2.0 * PAD + 40.0, hi.1 - lo.1 + 2.0 * PAD);
    let ports = ends
        .iter()
        .map(|&(e, _)| {
            let port = match item(e).and_then(|i| Some((i, *layout.nodes.get(&i)?))) {
                Some((i, at)) => Port {
                    at,
                    up: turned.contains(&i),
                },
                None => Port {
                    at: (size.0 / 2.0, size.1),
                    up: false,
                },
            };
            (e, port)
        })
        .collect();
    Block {
        size,
        layout,
        ports,
    }
}

/// Turns the bays of the items `up` over, above the busbars of the highest voltage level: those
/// that hang from these busbars only. Returns the items now above.
fn turn_over(inside: &Inside, layout: &mut Layout, up: &BTreeSet<usize>) -> BTreeSet<usize> {
    let bus = buses(inside);
    let mut adjacent: Vec<Vec<usize>> = vec![Vec::new(); inside.items.len()];
    for l in &inside.links {
        adjacent[l.item].push(l.junction);
        adjacent[l.junction].push(l.item);
    }
    // A bus is where its bar is: its busbar section's, where that is what is drawn.
    let bar_y = |j: usize| {
        std::iter::once(&j)
            .chain(&adjacent[j])
            .find(|&i| layout.sizes.contains_key(i))
            .or(Some(&j))
            .and_then(|i| layout.nodes.get(i))
            .map(|p| p.1)
    };
    let Some(first) = (0..bus.len())
        .filter(|&j| bus[j])
        .filter_map(|j| Some((bar_y(j)?, j)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
    else {
        return BTreeSet::new();
    };
    let group = inside.items[first.1].group;
    let bars: Vec<f64> = (0..bus.len())
        .filter(|&j| bus[j] && inside.items[j].group == group)
        .filter_map(bar_y)
        .collect();
    let (top, bottom) = (first.0, bars.iter().copied().fold(first.0, f64::max));

    let mut turned = BTreeSet::new();
    for &i in up {
        if turned.contains(&i) {
            continue;
        }
        let (mut bay, mut next) = (BTreeSet::from([i]), vec![i]);
        let mut hangs = true;
        while let Some(k) = next.pop() {
            for &o in &adjacent[k] {
                if bus[o] {
                    hangs &= inside.items[o].group == group;
                } else if bay.insert(o) {
                    next.push(o);
                }
            }
        }
        let below = |i: &usize| layout.nodes.get(i).is_some_and(|p| p.1 > bottom);
        if hangs && bay.iter().all(below) {
            turned.extend(bay);
        }
    }
    let over = |y: f64| if y > bottom { top + bottom - y } else { y };
    for i in &turned {
        if let Some(p) = layout.nodes.get_mut(i) {
            p.1 = over(p.1);
        }
    }
    for (k, l) in inside.links.iter().enumerate() {
        if (turned.contains(&l.item) || turned.contains(&l.junction))
            && let Some(route) = layout.edges.get_mut(&k)
        {
            for p in route {
                p.1 = over(p.1);
            }
        }
    }
    turned
}

/// What substation `n` holds, drawn as `layout` has it.
#[allow(clippy::too_many_arguments)]
fn contents(
    grid: &Grid,
    n: usize,
    inside: &Inside,
    layout: &Layout,
    at: impl Fn(&Point) -> Point,
    out: &mut Vec<Item>,
    terminals: &mut HashMap<String, Vec<String>>,
    joins: &mut HashMap<String, String>,
) {
    let kv = |i: usize| inside.items[i].group.and_then(|g| inside.groups[g].kv);
    for (k, l) in inside.links.iter().enumerate() {
        let (it, node) = (&inside.items[l.item], &inside.items[l.junction]);
        terminals
            .entry(it.id.clone())
            .or_default()
            .push(l.id.clone());
        joins.insert(l.id.clone(), node.id.clone());
        let points: Vec<Point> = match layout.edges.get(&k) {
            Some(route) if route.len() > 1 => route.iter().map(&at).collect(),
            _ => [l.item, l.junction]
                .iter()
                .filter_map(|i| layout.nodes.get(i))
                .map(&at)
                .collect(),
        };
        if points.len() < 2 || points.windows(2).all(|w| w[0] == w[1]) {
            continue;
        }
        out.push(Item {
            id: Some(l.id.clone()),
            class: "Terminal",
            label: it.label.clone(),
            kv: kv(l.junction).or_else(|| kv(l.item)),
            substation: Some(n),
            node: Some(node.id.clone()),
            connected: l.connected,
            points,
            ..Default::default()
        });
    }
    // A bus whose busbar section is the bar drawn is not drawn again at its end.
    let drawn: BTreeSet<usize> = inside
        .links
        .iter()
        .filter(|l| layout.sizes.contains_key(&l.item))
        .map(|l| l.junction)
        .collect();
    for (i, it) in inside.items.iter().enumerate() {
        let Some(p) = layout.nodes.get(&i) else {
            continue;
        };
        // What reaches another substation is drawn between them: a line altogether, other
        // equipment as its symbol where it is, in the one its edge starts at.
        let elsewhere = !it.far.is_empty()
            && (matches!(it.class, "ACLineSegment" | "DCLineSegment")
                || !grid
                    .edges
                    .iter()
                    .any(|e| e.source == n && e.id.split('#').next().unwrap_or(&e.id) == it.id));
        if elsewhere || it.junction && drawn.contains(&i) {
            continue;
        }
        let (x, y) = at(p);
        let points = match layout.sizes.get(&i) {
            Some(&(w, h)) if w >= h => vec![(x - w / 2.0, y), (x + w / 2.0, y)],
            Some(&(_, h)) => vec![(x, y - h / 2.0), (x, y + h / 2.0)],
            None => vec![(x, y)],
        };
        let mine = inside.links.iter().filter(|l| l.item == i);
        out.push(Item {
            id: Some(it.id.clone()),
            class: it.class,
            label: it.label.clone(),
            kv: if it.class == "PowerTransformer" {
                None
            } else {
                kv(i).or_else(|| mine.clone().find_map(|l| kv(l.junction)))
            },
            substation: Some(n),
            open: it.open,
            in_service: it.in_service,
            node: mine
                .clone()
                .next()
                .map(|l| inside.items[l.junction].id.clone()),
            terminals: mine.count(),
            points,
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const SVEDALA: &str = "Svedala/Svedala-Merged";

    fn drawn(dir: &str) -> (Grid, Page) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../CGMES-Test-Configurations/v3.0")
            .join(dir);
        let set = crate::testing::validate(&crate::testing::collect(&dir));
        let page = page(&set.grid).unwrap();
        (set.grid, page)
    }

    /// Whether the stretch `a` to `b`, level or upright, runs inside the box `lo` to `hi`.
    fn through((a, b): (Point, Point), (lo, hi): (Point, Point)) -> bool {
        a.0.min(b.0) < hi.0 && a.0.max(b.0) > lo.0 && a.1.min(b.1) < hi.1 && a.1.max(b.1) > lo.1
    }

    /// How long two stretches run on one another.
    fn shared((a, b): (Point, Point), (c, d): (Point, Point)) -> f64 {
        let over = |a: f64, b: f64, c: f64, d: f64| a.max(b).min(c.max(d)) - a.min(b).max(c.min(d));
        let same = |v: [f64; 4]| v.iter().all(|x| (x - v[0]).abs() < 1.0);
        if same([a.1, b.1, c.1, d.1]) {
            over(a.0, b.0, c.0, d.0)
        } else if same([a.0, b.0, c.0, d.0]) {
            over(a.1, b.1, c.1, d.1)
        } else {
            0.0
        }
    }

    #[test]
    fn substations_keep_apart_and_lines_keep_clear_of_them_and_each_other() {
        for dir in ["MicroGrid/MicroGrid-Type1/MicroGrid-Type1-Merged", SVEDALA] {
            let (grid, page) = drawn(dir);
            let frames: Vec<(usize, (Point, Point))> = page
                .items
                .iter()
                .filter(|it| it.class == "Substation" && it.points.len() > 1)
                .map(|it| (it.substation.unwrap(), (it.points[0], it.points[2])))
                .collect();
            assert_eq!(frames.len(), substations(&grid));
            for (i, (_, a)) in frames.iter().enumerate() {
                for (_, b) in &frames[i + 1..] {
                    assert!(!through((a.0, a.1), *b), "{dir}: {a:?} on {b:?}");
                }
            }
            // The lines are last, an edge each.
            let lines = &page.items[page.items.len() - grid.edges.len()..];
            let mut pieces: Vec<(usize, (Point, Point))> = Vec::new();
            for (k, line) in lines.iter().enumerate() {
                let edge = grid
                    .edges
                    .iter()
                    .find(|e| line.id.as_deref() == Some(&e.id))
                    .unwrap();
                for w in line.points.windows(2) {
                    let piece = (w[0], w[1]);
                    assert!(
                        w[0].0 == w[1].0 || w[0].1 == w[1].1,
                        "{} is level and upright",
                        line.label
                    );
                    for (n, frame) in &frames {
                        assert!(
                            *n == edge.source || *n == edge.target || !through(piece, *frame),
                            "{dir}: {} through {}",
                            line.label,
                            grid.nodes[*n].label
                        );
                    }
                    for (o, other) in &pieces {
                        assert!(
                            *o == k || shared(piece, *other) < 1.0,
                            "{dir}: {} on {}",
                            line.label,
                            lines[*o].label
                        );
                    }
                    pieces.push((k, piece));
                }
            }
        }
    }

    #[test]
    fn everything_a_substation_holds_is_drawn_once() {
        let (grid, page) = drawn(SVEDALA);
        let mut ids: Vec<&str> = page
            .items
            .iter()
            .filter_map(|it| it.id.as_deref())
            .collect();
        ids.sort();
        let all = ids.len();
        ids.dedup();
        assert_eq!(all, ids.len());
        for inside in grid.inside.values() {
            for it in inside.items.iter().filter(|it| !it.junction) {
                assert!(ids.binary_search(&it.id.as_str()).is_ok(), "{}", it.label);
            }
        }
        // Lines to substations above leave upwards.
        assert!(page.items.iter().any(|it| it.class == "ACLineSegment"
            && it.points.len() > 1
            && it.points[1].1 < it.points[0].1));
        // Each knows which terminal it starts at, for its flow.
        assert!(
            (page.items.iter())
                .filter(|it| it.class == "ACLineSegment")
                .all(|it| it.start.is_some())
        );
    }
}
