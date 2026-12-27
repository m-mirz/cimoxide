//! Whether a model's objects are those of its files.

use std::collections::BTreeMap;

use cimmodel::{CimDataset, FieldValue};

/// Each object's class and fields; what is there more than once in any order.
fn content(ds: &CimDataset) -> BTreeMap<&str, (&str, BTreeMap<&str, Vec<String>>)> {
    let objects = ds.entries.iter().map(|(id, e)| {
        let fields = e.fields().iter().map(|(key, value)| {
            let mut values: Vec<String> = match value {
                FieldValue::Text(v) | FieldValue::Resource(v) => vec![v.clone()],
                FieldValue::TextList(all) | FieldValue::ResourceList(all) => all.clone(),
            };
            values.sort();
            (*key, values)
        });
        (id.as_str(), (e.type_name(), fields.collect()))
    });
    objects.collect()
}

fn by_type(ds: &CimDataset) -> BTreeMap<&str, Vec<&str>> {
    let types = ds.by_type.iter().map(|(class, ids)| {
        let mut ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        ids.sort_unstable();
        (class.as_str(), ids)
    });
    types.collect()
}

/// That [`cimimport::read`] gives what the files of [`cimimport::convert`] decode to.
pub fn same(name: &str, bytes: &[u8]) {
    let options = Default::default();
    let model = cimimport::read(name, bytes, &options).unwrap();
    let written = cimimport::convert(name, bytes, &options).unwrap();
    let mut decoded = CimDataset::new();
    for (_, xml) in &written.files {
        decoded.merge(CimDataset::decode_str(xml).unwrap());
    }
    assert_eq!(model.profiles.len(), written.files.len(), "{name}");
    assert_eq!(
        (&model.notes, &model.models, &model.source),
        (&written.notes, &written.models, &written.source),
        "{name}"
    );
    let (ours, theirs) = (content(&model.ds), content(&decoded));
    for (id, object) in &ours {
        assert_eq!(Some(object), theirs.get(id), "{name}: {id}");
    }
    assert_eq!(ours.len(), theirs.len(), "{name}");
    assert_eq!(by_type(&model.ds), by_type(&decoded), "{name}");
}
