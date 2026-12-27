//! Where things are, for the GL.
//!
//! pandapower keeps positions as GeoJSON, whose coordinates are a longitude and a
//! latitude, but fills the same column with those of a drawing for a network that
//! has no others: small numbers too, and within the range. The lengths of the lines
//! tell: over the ground, a line is about as long as its ends are apart; in a
//! drawing, whose units are degrees then, it is a hundredth of that or less.

use std::collections::BTreeMap;

use serde_json::Value as Json;

use super::map::Map;
use super::parse::Row;
use crate::grid;

type Point = [f64; 2];

/// How long a line is to the distance of its ends, at the median, for positions to
/// be taken as those on the ground. Real grids have 1.0 to 1.1, drawings up to 0.4.
const LIKELY: std::ops::Range<f64> = 0.6..10.0;

/// The points of a `Point` or a `LineString`.
fn points(row: Row) -> Vec<Point> {
    let parsed;
    let geo = match row.get("geo") {
        Some(Json::String(text)) => {
            parsed = serde_json::from_str(text).unwrap_or_default();
            &parsed
        }
        Some(geo) => geo,
        None => return Vec::new(),
    };
    let point = |v: &Json| Some([v.get(0)?.as_f64()?, v.get(1)?.as_f64()?]);
    let coordinates = &geo["coordinates"];
    match geo["type"].as_str() {
        Some("Point") => point(coordinates).into_iter().collect(),
        Some("LineString") => {
            let all = coordinates.as_array().into_iter().flatten();
            all.map(point).collect::<Option<_>>().unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Kilometres between two points on the ground.
fn apart([x, y]: Point, [u, v]: Point) -> f64 {
    let half = |a: f64, b: f64| ((a - b).to_radians() / 2.0).sin().powi(2);
    let h = half(v, y) + y.to_radians().cos() * v.to_radians().cos() * half(u, x);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

impl Map<'_> {
    /// Whether the positions of the buses `at` are on the ground.
    fn on_the_ground(&self, at: &[Option<Point>]) -> bool {
        let earthly = |p: &Point| p[0].abs() <= 180.0 && p[1].abs() <= 90.0;
        if !at.iter().flatten().all(earthly) {
            return false;
        }
        let ratios = self.net.table("line").rows().filter_map(|row| {
            let [a, b] = ["from_bus", "to_bus"].map(|c| at[self.bus_of(row, c)?]);
            let km = apart(a?, b?);
            // Less than a metre says nothing.
            (km > 1e-3).then_some(row.positive("length_km")? / km)
        });
        let mut ratios: Vec<f64> = ratios.collect();
        ratios.sort_by(f64::total_cmp);
        let median = ratios.get(ratios.len() / 2);
        median.is_none_or(|m| LIKELY.contains(m))
    }

    /// The positions of substations, of busbars elsewhere, and the courses of lines.
    pub(super) fn places(&mut self) {
        let net = self.net;
        let at: Vec<Option<Point>> = (self.buses.iter())
            .map(|bus| points(bus.row).first().copied())
            .collect();
        let placed = |row: &Row| row.get("geo").is_some();
        if !self.on_the_ground(&at) {
            for table in ["bus", "line"] {
                for row in net.table(table).rows().filter(placed) {
                    self.keep(
                        row,
                        &["geo"],
                        "position(s) that are no longitudes and latitudes, but those of a drawing",
                    );
                }
            }
            return;
        }
        let mut of: BTreeMap<String, Vec<Point>> = BTreeMap::new();
        for (i, p) in at.iter().enumerate() {
            if let Some(p) = p {
                let substation = self.place(i).substation.clone();
                of.entry(substation).or_default().push(*p);
            }
        }
        let mean = |all: &Vec<Point>| -> Point {
            let n = all.len() as f64;
            match all.iter().all(|p| *p == all[0]) {
                true => all[0],
                false => [0, 1].map(|c| all.iter().map(|p| p[c]).sum::<f64>() / n),
            }
        };
        let of: BTreeMap<String, Point> =
            of.iter().map(|(id, all)| (id.clone(), mean(all))).collect();
        let mut all: Vec<(String, Vec<Point>)> =
            of.iter().map(|(id, p)| (id.clone(), vec![*p])).collect();
        for (i, p) in at.iter().enumerate() {
            let Some(p) = p.filter(|p| of[&self.place(i).substation] != *p) else {
                continue;
            };
            let row = self.buses[i].row;
            let id = self.ids[&("bus".to_string(), row.index().to_string())].clone();
            if self.b.class_of(&id) == "BusbarSection" {
                all.push((id, vec![p]));
            } else {
                self.keep(
                    row,
                    &["geo"],
                    "position(s) of buses without a busbar, apart from their substation's",
                );
            }
        }
        for row in net.table("line").rows().filter(placed) {
            let id = self.ids.get(&("line".to_string(), row.index().to_string()));
            match (points(row), id) {
                (course, Some(id)) if course.len() > 1 => all.push((id.clone(), course)),
                _ => self.keep(row, &["geo"], "course(s) of a line of less than two points"),
            }
        }
        self.placed = !all.is_empty();
        if self.placed {
            grid::locations(&mut self.b, all);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_degree_of_latitude_is_111_km() {
        assert!((apart([8.0, 48.0], [8.0, 49.0]) - 111.19).abs() < 0.01);
        assert!((apart([8.0, 60.0], [9.0, 60.0]) - 55.6).abs() < 0.1);
    }
}
