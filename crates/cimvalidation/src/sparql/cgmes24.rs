//! The `sh:sparql` rule of CGMES 2.4.15's constraint files; the rest of them is in the shape
//! table.

use std::collections::BTreeMap;

use cimmodel::CimDataset;

use crate::Violation;

/// The tags of the files that state it: the equipment's, but for the variant with both
/// additions.
const TAGS: [&str; 3] = ["EQ", "EQ+OP", "EQ+SC"];

/// `cc:ClassCount-property`: how many objects of each class the file has, reported at its
/// header.
pub(crate) fn class_count(ds: &CimDataset, tag: &str) -> Vec<Violation> {
    if !TAGS.contains(&tag) {
        return Vec::new();
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for class in ds.entries.values().flat_map(|e| e.types()) {
        *counts
            .entry(format!("{}{}", class.ns, class.local))
            .or_default() += 1;
    }
    let headers = (ds.entries.iter())
        .filter(|(_, e)| (e.types()).any(|c| matches!(c.qualified, "FullModel" | "nc:Dataset")));
    headers
        .flat_map(|(id, header)| {
            counts.iter().map(move |(class, n)| Violation {
                object_id: id.clone(),
                rule_id: "cc:ClassCount-property".into(),
                class: header.type_name().to_string(),
                property: "type".into(),
                message: format!("The class {class} appears {n} times in the data graph."),
                severity: "sh:Info".into(),
                name: "ClassCount".into(),
                description: "Counts instance of classes present in the data graph.".into(),
            })
        })
        .collect()
}
