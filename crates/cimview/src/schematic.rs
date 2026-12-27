//! The grid's automatic layout as a schematic: lines only horizontal, vertical or at 45°, as
//! transmission overview diagrams draw them.
//!
//! The positions [`crate::layout::force`] finds are snapped to a lattice, the busiest node first,
//! one that would land on another taking the nearest free point. Each line then runs from lattice
//! point to lattice point in at most three straight pieces, each along an axis or a diagonal: of
//! the shapes it can take (straight; a diagonal and a straight piece, either way round; a
//! straight piece, a diagonal and another), the one that passes through no other node, shares no
//! piece with a line already drawn, crosses the fewest, and bends least. The shorter lines go
//! first, so that local connections keep the plainest shapes. Lines joining the same two nodes
//! (double circuits) run side by side, stepped aside where they leave a node.
//!
//! Linear in the lines times their lengths on the lattice, and deterministic.

use std::collections::{BTreeMap, HashMap, HashSet};

/// The lattice spacing, in the units of the positions it snaps ([`crate::layout::force`]'s, a
/// line's ideal length being one): a line spans about two points.
const STEP: f64 = 0.5;

/// What a shape costs: passing through another node, sharing a piece with a line drawn, crossing
/// one, and each bend.
const THROUGH_NODE: u32 = 40;
const SHARED: u32 = 12;
const CROSSING: u32 = 3;
const BEND: u32 = 1;

type Point = (i64, i64);

/// A schematic: each node's position and each edge's route, from its source to its target (in
/// [`crate::layout::force`]'s units; a loop has none), and the track each edge runs on.
#[derive(Debug, PartialEq)]
pub struct Schematic {
    pub nodes: Vec<(f64, f64)>,
    pub routes: Vec<Vec<(f64, f64)>>,
    /// How many line spacings aside each edge runs from its route, to the left of its way from
    /// source to target (negative: to the right), so that lines sharing a stretch — two circuits
    /// between the same nodes, or lines whose routes meet — are drawn side by side: the views
    /// space them by what they draw, in pixels.
    pub tracks: Vec<i32>,
}

/// Nodes at `pos` (in [`crate::layout::force`]'s units) and their `edges`, as a schematic.
pub fn octilinear(pos: &[(f64, f64)], edges: &[(usize, usize)]) -> Schematic {
    let at = snap(pos, edges);
    let unit = |p: Point| (p.0 as f64 * STEP, p.1 as f64 * STEP);
    let taken: HashSet<Point> = at.iter().copied().collect();

    // The edges by the two nodes they join; the pairs, shortest first.
    let mut pairs: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (k, &(a, b)) in edges.iter().enumerate() {
        if a != b {
            pairs.entry((a.min(b), a.max(b))).or_default().push(k);
        }
    }
    let mut order: Vec<(usize, usize)> = pairs.keys().copied().collect();
    let span = |&(a, b): &(usize, usize)| {
        let (d0, d1) = ((at[b].0 - at[a].0).abs(), (at[b].1 - at[a].1).abs());
        (d0.max(d1), d0.min(d1))
    };
    order.sort_by_key(|p| (span(p), *p));

    let mut drawn = Drawn::default();
    let mut paths: Vec<Vec<Point>> = vec![Vec::new(); edges.len()];
    let mut walked = Vec::new();
    for pair in order {
        let (a, b) = pair;
        let path = shapes(at[a], at[b])
            .into_iter()
            .map(|path| (drawn.cost(&path, &taken), path))
            .min_by_key(|(cost, _)| *cost)
            .map(|(_, path)| path)
            .expect("a shape at least");
        drawn.add(&path);
        for &k in &pairs[&pair] {
            // From the edge's own source to its target.
            paths[k] = if edges[k].0 == a {
                path.clone()
            } else {
                path.iter().rev().copied().collect()
            };
            walked.push(k);
        }
    }

    // Tracks: each edge, in the order routed, on the track nearest its route that none drawn
    // before it takes on any piece it shares. A track to the left of one way along a piece is to
    // the right of the other, so each is kept as the piece's own side.
    let mut sides: HashMap<(Point, Point), HashSet<i32>> = HashMap::new();
    let mut tracks = vec![0; edges.len()];
    for k in walked {
        let pieces: Vec<((Point, Point), i32)> = steps(&paths[k])
            .map(|(p, d)| {
                let q = (p.0 + d.0, p.1 + d.1);
                (piece(p, q), if p <= q { 1 } else { -1 })
            })
            .collect();
        let free = |t: i32| {
            pieces
                .iter()
                .all(|(key, sign)| !sides.get(key).is_some_and(|s| s.contains(&(t * sign))))
        };
        let track = (0..)
            .flat_map(|i: i32| if i == 0 { vec![0] } else { vec![i, -i] })
            .find(|&t| free(t))
            .expect("a free track");
        for (key, sign) in pieces {
            sides.entry(key).or_default().insert(track * sign);
        }
        tracks[k] = track;
    }
    Schematic {
        nodes: at.into_iter().map(unit).collect(),
        routes: paths
            .into_iter()
            .map(|p| p.into_iter().map(unit).collect())
            .collect(),
        tracks,
    }
}

/// An edge's route and the track it runs on, as a [`Schematic`] has them.
pub type Route = (Vec<(f64, f64)>, i32);

/// A schematic carried over an edit of what it draws: node `i` where `kept[i]` has it, edge `k`
/// along the route and on the track `routes[k]` has for it, both in [`crate::layout::force`]'s
/// units as [`octilinear`] gives them. Nothing kept moves. Each other node goes to the free lattice
/// point nearest the middle of its placed neighbours, off the routes kept; one joined to nothing
/// placed, in a row below the rest. Each other edge is routed as [`octilinear`] routes it, around
/// what is drawn, beside an edge kept between the same nodes, and given the nearest free track.
pub fn extend(
    kept: &[Option<(f64, f64)>],
    edges: &[(usize, usize)],
    routes: &[Option<Route>],
) -> Schematic {
    let lattice = |p: &(f64, f64)| ((p.0 / STEP).round() as i64, (p.1 / STEP).round() as i64);
    let unit = |p: Point| (p.0 as f64 * STEP, p.1 as f64 * STEP);
    let mut at: Vec<Option<Point>> = kept.iter().map(|p| p.as_ref().map(lattice)).collect();
    let mut paths: Vec<Vec<Point>> = vec![Vec::new(); edges.len()];
    let mut tracks = vec![0; edges.len()];
    let mut drawn = Drawn::default();
    let mut sides: HashMap<(Point, Point), HashSet<i32>> = HashMap::new();
    let pieces_of = |path: &[Point]| -> Vec<((Point, Point), i32)> {
        steps(path)
            .map(|(p, d)| {
                let q = (p.0 + d.0, p.1 + d.1);
                (piece(p, q), if p <= q { 1 } else { -1 })
            })
            .collect()
    };
    // What is kept: its nodes' points, and every point its routes pass, where a node put would
    // sit on a line.
    let mut busy: HashSet<Point> = at.iter().flatten().copied().collect();
    let mut routed = vec![false; edges.len()];
    for (k, kept) in routes.iter().enumerate() {
        let Some((route, track)) = kept else {
            continue;
        };
        let path: Vec<Point> = route.iter().map(lattice).collect();
        if path.len() < 2 || edges[k].0 == edges[k].1 {
            continue;
        }
        drawn.add(&path);
        for (p, d) in steps(&path) {
            busy.insert(p);
            busy.insert((p.0 + d.0, p.1 + d.1));
        }
        for (key, sign) in pieces_of(&path) {
            sides.entry(key).or_default().insert(track * sign);
        }
        paths[k] = path;
        tracks[k] = *track;
        routed[k] = true;
    }

    // The nodes new: beside their neighbours placed, in rounds, so that a chain of them follows
    // from what is kept.
    let mut neighbours = vec![Vec::new(); at.len()];
    for &(a, b) in edges {
        if a != b {
            neighbours[a].push(b);
            neighbours[b].push(a);
        }
    }
    loop {
        let mut placed = false;
        for i in 0..at.len() {
            if at[i].is_some() {
                continue;
            }
            let known: Vec<Point> = neighbours[i].iter().filter_map(|&n| at[n]).collect();
            if known.is_empty() {
                continue;
            }
            let n = known.len() as f64;
            let x = known.iter().map(|p| p.0 as f64).sum::<f64>() / n;
            let y = known.iter().map(|p| p.1 as f64).sum::<f64>() / n;
            let p = nearest_free((x.round() as i64, y.round() as i64), (x, y), &busy);
            busy.insert(p);
            at[i] = Some(p);
            placed = true;
        }
        if !placed {
            break;
        }
    }
    let bottom = busy.iter().map(|p| p.1).max().unwrap_or(0) + 2;
    let mut x = busy.iter().map(|p| p.0).min().unwrap_or(0);
    for p in at.iter_mut().filter(|p| p.is_none()) {
        while busy.contains(&(x, bottom)) {
            x += 2;
        }
        busy.insert((x, bottom));
        *p = Some((x, bottom));
        x += 2;
    }
    let at: Vec<Point> = at.into_iter().map(|p| p.expect("placed")).collect();
    let taken: HashSet<Point> = at.iter().copied().collect();

    // The edges new, by the two nodes they join, shortest first; beside one kept between them.
    let mut pairs: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    let mut beside: HashMap<(usize, usize), usize> = HashMap::new();
    for (k, &(a, b)) in edges.iter().enumerate() {
        if a == b {
            continue;
        }
        let pair = (a.min(b), a.max(b));
        if routed[k] {
            beside.entry(pair).or_insert(k);
        } else {
            pairs.entry(pair).or_default().push(k);
        }
    }
    let mut order: Vec<(usize, usize)> = pairs.keys().copied().collect();
    let span = |&(a, b): &(usize, usize)| {
        let (d0, d1) = ((at[b].0 - at[a].0).abs(), (at[b].1 - at[a].1).abs());
        (d0.max(d1), d0.min(d1))
    };
    order.sort_by_key(|p| (span(p), *p));
    let mut walked = Vec::new();
    for pair in order {
        let (a, b) = pair;
        let path = match beside.get(&pair) {
            Some(&j) if paths[j].first() == Some(&at[a]) => paths[j].clone(),
            Some(&j) => paths[j].iter().rev().copied().collect(),
            None => {
                let path = shapes(at[a], at[b])
                    .into_iter()
                    .map(|path| (drawn.cost(&path, &taken), path))
                    .min_by_key(|(cost, _)| *cost)
                    .map(|(_, path)| path)
                    .expect("a shape at least");
                drawn.add(&path);
                path
            }
        };
        for &k in &pairs[&pair] {
            paths[k] = if edges[k].0 == a {
                path.clone()
            } else {
                path.iter().rev().copied().collect()
            };
            walked.push(k);
        }
    }
    for k in walked {
        let pieces = pieces_of(&paths[k]);
        let free = |t: i32| {
            pieces
                .iter()
                .all(|(key, sign)| !sides.get(key).is_some_and(|s| s.contains(&(t * sign))))
        };
        let track = (0..)
            .flat_map(|i: i32| if i == 0 { vec![0] } else { vec![i, -i] })
            .find(|&t| free(t))
            .expect("a free track");
        for (key, sign) in pieces {
            sides.entry(key).or_default().insert(track * sign);
        }
        tracks[k] = track;
    }
    Schematic {
        nodes: at.into_iter().map(unit).collect(),
        routes: paths
            .into_iter()
            .map(|p| p.into_iter().map(unit).collect())
            .collect(),
        tracks,
    }
}

/// Each node's lattice point: the nearest free one to its position, the nodes with most edges
/// placed first.
pub(crate) fn snap(pos: &[(f64, f64)], edges: &[(usize, usize)]) -> Vec<Point> {
    let mut degree = vec![0usize; pos.len()];
    for &(a, b) in edges {
        degree[a] += 1;
        degree[b] += 1;
    }
    let mut order: Vec<usize> = (0..pos.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(degree[i]), i));
    let mut taken: HashSet<Point> = HashSet::new();
    let mut at = vec![(0, 0); pos.len()];
    for i in order {
        let (x, y) = (pos[i].0 / STEP, pos[i].1 / STEP);
        let home = (x.round() as i64, y.round() as i64);
        let best = nearest_free(home, (x, y), &taken);
        taken.insert(best);
        at[i] = best;
    }
    at
}

/// The free lattice point nearest `(x, y)` (in lattice units), `home` its rounding: `home` itself
/// where it is free, else the nearest of the first ring around it to hold a free point.
fn nearest_free(home: Point, (x, y): (f64, f64), taken: &HashSet<Point>) -> Point {
    if !taken.contains(&home) {
        return home;
    }
    for r in 1i64.. {
        let mut ring: Vec<Point> = (-r..=r)
            .flat_map(|i| {
                [
                    (home.0 + i, home.1 - r),
                    (home.0 + i, home.1 + r),
                    (home.0 - r, home.1 + i),
                    (home.0 + r, home.1 + i),
                ]
            })
            .filter(|p| !taken.contains(p))
            .collect();
        if ring.is_empty() {
            continue;
        }
        ring.sort_by(|p, q| {
            let d = |p: &Point| (p.0 as f64 - x).powi(2) + (p.1 as f64 - y).powi(2);
            d(p).total_cmp(&d(q)).then(p.cmp(q))
        });
        return ring[0];
    }
    unreachable!("a ring holds a free point")
}

/// The shapes a line from `a` to `b` can take, as its lattice points, ends included: straight
/// where it can be; else a diagonal and a straight piece, either way round, and, where the
/// straight part is long enough to halve, a diagonal between its halves.
fn shapes(a: Point, b: Point) -> Vec<Vec<Point>> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (ax, ay) = (dx.abs(), dy.abs());
    if ax == 0 || ay == 0 || ax == ay {
        return vec![vec![a, b]];
    }
    let m = ax.min(ay);
    let r = ax.max(ay) - m;
    let diagonal = (dx.signum(), dy.signum());
    let straight = if ax > ay {
        (dx.signum(), 0)
    } else {
        (0, dy.signum())
    };
    let go = |p: Point, d: Point, n: i64| (p.0 + d.0 * n, p.1 + d.1 * n);
    let mut out = vec![
        vec![a, go(a, diagonal, m), b],
        vec![a, go(a, straight, r), b],
    ];
    if r >= 2 {
        let h = go(a, straight, r / 2);
        out.push(vec![a, h, go(h, diagonal, m), b]);
    }
    out
}

/// The lattice's unit pieces lines are drawn along, and the nodes' points.
#[derive(Default)]
struct Drawn {
    pieces: HashSet<(Point, Point)>,
}

/// A unit piece, the same whichever way it is walked.
fn piece(p: Point, q: Point) -> (Point, Point) {
    if p <= q { (p, q) } else { (q, p) }
}

/// Each unit step along `path`: from where, and which way.
fn steps(path: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    path.windows(2).flat_map(|w| {
        let (p, q) = (w[0], w[1]);
        let d = ((q.0 - p.0).signum(), (q.1 - p.1).signum());
        let n = (q.0 - p.0).abs().max((q.1 - p.1).abs());
        (0..n).map(move |i| ((p.0 + d.0 * i, p.1 + d.1 * i), d))
    })
}

impl Drawn {
    fn cost(&self, path: &[Point], nodes: &HashSet<Point>) -> u32 {
        let (a, b) = (path[0], path[path.len() - 1]);
        let mut cost = BEND * (path.len() as u32 - 2);
        for (p, d) in steps(path) {
            let q = (p.0 + d.0, p.1 + d.1);
            if q != b && q != a && nodes.contains(&q) {
                cost += THROUGH_NODE;
            }
            if self.pieces.contains(&piece(p, q)) {
                cost += SHARED;
            }
            // A diagonal crosses the other diagonal of its square.
            if d.0 != 0
                && d.1 != 0
                && self
                    .pieces
                    .contains(&piece((p.0 + d.0, p.1), (p.0, p.1 + d.1)))
            {
                cost += CROSSING;
            }
        }
        cost
    }

    fn add(&mut self, path: &[Point]) {
        for (p, d) in steps(path) {
            self.pieces.insert(piece(p, (p.0 + d.0, p.1 + d.1)));
        }
    }
}

/// Lines crossing others where the shapes are drawn, counted for the tests: each pair of unit
/// pieces crossing in a square.
#[cfg(test)]
fn crossings(routes: &[Vec<(f64, f64)>]) -> usize {
    let mut drawn: HashMap<(Point, Point), usize> = HashMap::new();
    let lattice = |p: (f64, f64)| ((p.0 / STEP).round() as i64, (p.1 / STEP).round() as i64);
    let mut count = 0;
    for (k, r) in routes.iter().enumerate() {
        let path: Vec<Point> = r.iter().map(|&p| lattice(p)).collect();
        let mut path = path;
        path.dedup();
        for (p, d) in steps(&path) {
            if d.0 != 0
                && d.1 != 0
                && drawn
                    .get(&piece((p.0 + d.0, p.1), (p.0, p.1 + d.1)))
                    .is_some_and(|&o| o != k)
            {
                count += 1;
            }
        }
        for (p, d) in steps(&path) {
            drawn.insert(piece(p, (p.0 + d.0, p.1 + d.1)), k);
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each piece of each route along an axis or a diagonal.
    fn octilinear_pieces(routes: &[Vec<(f64, f64)>]) -> bool {
        routes.iter().all(|r| {
            r.windows(2).all(|w| {
                let (dx, dy) = ((w[1].0 - w[0].0).abs(), (w[1].1 - w[0].1).abs());
                dx < 1e-9 || dy < 1e-9 || (dx - dy).abs() < 1e-9
            })
        })
    }

    #[test]
    fn lines_run_along_axes_and_diagonals() {
        let pos = [(0.0, 0.0), (1.7, 0.6), (0.4, 1.9), (2.2, 2.4), (-1.3, 0.8)];
        let edges = [(0, 1), (0, 2), (1, 3), (2, 3), (0, 4), (4, 2)];
        let Schematic { nodes, routes, .. } = octilinear(&pos, &edges);
        assert!(octilinear_pieces(&routes), "{routes:?}");
        for (k, &(a, b)) in edges.iter().enumerate() {
            assert_eq!(
                routes[k].first(),
                Some(&nodes[a]),
                "edge {k} from its source"
            );
            assert_eq!(routes[k].last(), Some(&nodes[b]), "edge {k} to its target");
            assert!(routes[k].len() <= 4, "at most two bends: {:?}", routes[k]);
        }
    }

    #[test]
    fn nodes_keep_apart_and_near_where_they_were() {
        // Three on top of each other: each its own point, the nearest free ones.
        let pos = [(0.0, 0.0), (0.01, 0.0), (0.0, 0.02), (3.0, 3.0)];
        let Schematic { nodes, .. } = octilinear(&pos, &[(0, 3), (1, 3), (2, 3)]);
        let distinct: HashSet<(i64, i64)> = nodes
            .iter()
            .map(|p| ((p.0 * 100.0).round() as i64, (p.1 * 100.0).round() as i64))
            .collect();
        assert_eq!(distinct.len(), 4);
        assert!(
            nodes
                .iter()
                .zip(&pos)
                .all(|(p, q)| (p.0 - q.0).abs() <= 2.0 * STEP && (p.1 - q.1).abs() <= 2.0 * STEP)
        );
    }

    #[test]
    fn a_line_goes_round_a_node_in_its_way() {
        // A straight line from 0 to 2 would pass through 1.
        let pos = [(0.0, 0.0), (1.0, 0.0), (2.0, 0.5)];
        let Schematic { nodes, routes, .. } = octilinear(&pos, &[(0, 2), (0, 1)]);
        let through = |r: &Vec<(f64, f64)>, p: (f64, f64)| {
            r.windows(2).any(|w| {
                let (a, b) = (w[0], w[1]);
                let cross = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
                let within = (p.0 - a.0) * (p.0 - b.0) <= 1e-9 && (p.1 - a.1) * (p.1 - b.1) <= 1e-9;
                cross.abs() < 1e-9 && within && p != a && p != b
            })
        };
        assert!(
            !through(&routes[0], nodes[1]),
            "{:?} through {:?}",
            routes[0],
            nodes[1]
        );
    }

    #[test]
    fn double_circuits_run_side_by_side() {
        let pos = [(0.0, 0.0), (2.0, 1.0)];
        let Schematic {
            nodes,
            routes,
            tracks,
        } = octilinear(&pos, &[(0, 1), (1, 0), (0, 1)]);
        assert!(octilinear_pieces(&routes), "{routes:?}");
        // One route, three tracks: one each side of the middle one.
        assert_eq!(routes[0], routes[2]);
        assert_eq!(
            routes[1],
            routes[0].iter().rev().copied().collect::<Vec<_>>()
        );
        assert_eq!(
            routes[1][0], nodes[1],
            "the one written the other way round, from its own source"
        );
        // The second, walked the other way, on its own left: the first's right; the third on the
        // first's left.
        assert_eq!(tracks, vec![0, 1, 1]);
    }

    #[test]
    fn lines_sharing_a_stretch_take_tracks_of_their_own() {
        // 0 and 1 both reach 2 along the same diagonal from the left.
        let pos = [(0.0, 0.0), (-1.0, 0.0), (1.5, 1.5)];
        let Schematic { routes, tracks, .. } = octilinear(&pos, &[(0, 2), (1, 2)]);
        let shared = routes[0]
            .windows(2)
            .any(|w| routes[1].windows(2).any(|v| v == w));
        if shared {
            assert_ne!(tracks[0], tracks[1], "{routes:?} {tracks:?}");
        }
        assert!(tracks.contains(&0));
    }

    #[test]
    fn the_same_grid_the_same_schematic() {
        let pos: Vec<(f64, f64)> = (0..60)
            .map(|i| (((i * 37) % 23) as f64 * 0.7, ((i * 53) % 19) as f64 * 0.6))
            .collect();
        let edges: Vec<(usize, usize)> = (0..59).map(|i| (i, (i * 7 + 3) % 60)).collect();
        assert_eq!(octilinear(&pos, &edges), octilinear(&pos, &edges));
        let Schematic { routes, .. } = octilinear(&pos, &edges);
        assert!(octilinear_pieces(&routes));
        assert!(crossings(&routes) < edges.len());
    }
}

#[cfg(test)]
mod timing {
    /// RealGrid's size: 4875 nodes, 7752 edges, laid out by force first. `cargo test --release -- --ignored`.
    #[test]
    #[ignore]
    fn realgrid_sized() {
        let n = 4875;
        let mut edges: Vec<(usize, usize)> = (1..n).map(|i| (i, (i * 7919) % i)).collect();
        edges.extend((0..2878).map(|i| ((i * 31) % n, (i * 31 + 17) % n)));
        let pos = crate::layout::force(n, &edges);
        let t = std::time::Instant::now();
        let super::Schematic { routes, .. } = super::octilinear(&pos, &edges);
        eprintln!("octilinear: {:?} for {} routes", t.elapsed(), routes.len());
    }
}

#[cfg(test)]
mod shared_count {
    /// How many unit pieces lines between different pairs share, on SmallGrid and RealGrid.
    #[test]
    #[ignore]
    fn shared_pieces() {
        for dir in ["SmallGrid/SmallGrid-Merged", "RealGrid/RealGrid-Merged"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../testdata/CGMES-Test-Configurations/v3.0")
                .join(dir);
            let read = crate::testing::collect(&path);
            let datasets: Vec<cimmodel::CimDataset> = read
                .iter()
                .map(|(_, t)| cimmodel::CimDataset::decode_str(t).unwrap())
                .collect();
            let m = crate::grid::Model::new(&datasets);
            let g = crate::grid::build(&m);
            let auto = g.auto.as_ref().unwrap();
            let mut seen: std::collections::HashMap<((i64, i64), (i64, i64)), (usize, usize)> =
                std::collections::HashMap::new();
            let (mut shared, mut total) = (0, 0);
            let mut high = 0;
            for (&k, r) in &auto.edges {
                let e = &g.edges[k];
                let pair = (e.source.min(e.target), e.source.max(e.target));
                let lattice: Vec<(i64, i64)> = r
                    .iter()
                    .map(|p| {
                        (
                            (p.0 / super::STEP).round() as i64,
                            (p.1 / super::STEP).round() as i64,
                        )
                    })
                    .collect();
                for (p, d) in super::steps(&lattice) {
                    let q = (p.0 + d.0, p.1 + d.1);
                    let key = if p <= q { (p, q) } else { (q, p) };
                    total += 1;
                    if let Some(o) = seen.get(&key) {
                        if *o != pair {
                            shared += 1;
                            if e.kv.is_some_and(|v| v >= 300.0) {
                                high += 1;
                            }
                        }
                    } else {
                        seen.insert(key, pair);
                    }
                }
            }
            eprintln!(
                "{dir}: {shared} of {total} unit pieces shared between different pairs, {high} on ≥300 kV lines"
            );
        }
    }
}
