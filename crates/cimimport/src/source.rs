//! What a conversion leaves out, as data: the source's own names, units and
//! signs, linked to the objects it belongs to.
//!
//! CGMES has no place for some of what a grid file says, a MATPOWER case's
//! generation costs for one. [`Converted::notes`](crate::Converted::notes) says
//! so to a reader; the [`SourceData`] beside them holds the values, for a program
//! that knows what to do with them. Nothing here interprets them: a common model
//! of costs or controls across formats would be a second grid model beside CGMES.
//!
//! It is no copy of the source: what the model holds is not in it. Only of a DGS
//! file does an object that lost something have its whole row, as the columns
//! that say what differ by who exported the file.

use serde_json::{Map, Number, Value as Json};

/// What a conversion left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceData {
    /// The source's format, `matpower`: names and units in the records are its.
    pub format: String,
    /// Values of the whole case that the records cannot be read without, such
    /// as `baseMVA`.
    pub values: Fields,
    pub records: Vec<SourceRecord>,
}

/// Fields of one row of the source. A row can have several records, one for
/// each thing about it that was left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceRecord {
    /// The table the row is in, as the source calls it: `gencost`.
    pub table: String,
    /// What tells the row in its table: its number from 1, or the source's own
    /// identifier.
    pub key: String,
    /// The mRIDs of the objects the row became or describes, as the files have
    /// them in `rdf:ID`; none where the model has no such object.
    pub objects: Vec<String>,
    /// Whether the object's terminal 1 is at the row's second side (MATPOWER's
    /// to bus): a value with a direction, such as an angle limit, then has the
    /// other sign seen from the object.
    pub reversed: bool,
    pub fields: Fields,
}

/// Names and values, in the source's order.
pub type Fields = Vec<(String, Value)>;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Text(String),
    Numbers(Vec<f64>),
}

impl SourceData {
    pub(crate) fn of(format: &str) -> Self {
        Self {
            format: format.to_string(),
            ..Self::default()
        }
    }

    /// Keeps `records` and says so in `notes`, by their number. The one way to
    /// note what is left out with its data, so that neither is without the other.
    pub(crate) fn leave_out(
        &mut self,
        notes: &mut Vec<String>,
        records: Vec<SourceRecord>,
        note: impl FnOnce(usize) -> String,
    ) {
        if !records.is_empty() {
            notes.push(note(records.len()));
            self.records.extend(records);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The file for it, `<stem>.source.json` and its text, to write beside the
    /// model's; none where nothing was left out. `of` is the source's name.
    pub fn file(&self, stem: &str, of: &str) -> Option<(String, String)> {
        (!self.is_empty()).then(|| (format!("{stem}.source.json"), self.to_json(of)))
    }

    /// As JSON, a record a line: `format`, `file` (the source's name), `values`
    /// and `records`. `objects`, `reversed` and `values` are left out where
    /// empty or false; a number JSON has no form for is a text, `inf`.
    pub fn to_json(&self, file: &str) -> String {
        let mut text = format!(
            "{{\n  \"format\": {},\n  \"file\": {},\n",
            Json::from(self.format.as_str()),
            Json::from(file)
        );
        if !self.values.is_empty() {
            text += &format!("  \"values\": {},\n", object(&self.values));
        }
        text += "  \"records\": [";
        for (k, record) in self.records.iter().enumerate() {
            text += if k == 0 { "\n    " } else { ",\n    " };
            text += &record.to_json().to_string();
        }
        text + "\n  ]\n}\n"
    }
}

/// What a conversion says of itself, as it goes: its notes, and the data that
/// was left out.
pub(crate) struct Report {
    pub notes: Vec<String>,
    pub source: SourceData,
}

impl Report {
    pub fn of(format: &str) -> Self {
        Self {
            notes: Vec::new(),
            source: SourceData::of(format),
        }
    }

    /// Notes `text`, which goes on after how many it is of; nothing for none.
    pub fn note(&mut self, count: usize, text: &str) {
        if count > 0 {
            self.notes.push(format!("{count} {text}"));
        }
    }

    /// As [`note`](Self::note), of data that was left out, which it keeps.
    pub fn lose(&mut self, records: Vec<SourceRecord>, text: &str) {
        let note = |count| format!("{count} {text}");
        self.source.leave_out(&mut self.notes, records, note);
    }
}

impl SourceRecord {
    pub(crate) fn new(table: &str, key: impl ToString, fields: Fields) -> Self {
        Self {
            table: table.to_string(),
            key: key.to_string(),
            fields,
            ..Self::default()
        }
    }

    /// The record, of `objects`.
    pub(crate) fn at<S: ToString>(mut self, objects: impl IntoIterator<Item = S>) -> Self {
        self.objects = objects.into_iter().map(|id| id.to_string()).collect();
        self
    }

    pub fn to_json(&self) -> Json {
        let mut out = Map::new();
        out.insert("table".into(), self.table.as_str().into());
        out.insert("key".into(), self.key.as_str().into());
        if !self.objects.is_empty() {
            out.insert("objects".into(), self.objects.clone().into());
        }
        if self.reversed {
            out.insert("reversed".into(), true.into());
        }
        out.insert("fields".into(), object(&self.fields));
        out.into()
    }
}

fn object(fields: &[(String, Value)]) -> Json {
    let fields = fields.iter().map(|(name, v)| (name.clone(), v.to_json()));
    Json::Object(fields.collect())
}

/// `values` under `names`.
pub(crate) fn named<const N: usize>(names: [&str; N], values: [f64; N]) -> Fields {
    let named = names.into_iter().zip(values);
    named
        .map(|(name, v)| (name.to_string(), Value::Number(v)))
        .collect()
}

impl Value {
    pub fn to_json(&self) -> Json {
        match self {
            Value::Number(v) => number(*v),
            Value::Text(text) => text.as_str().into(),
            Value::Numbers(all) => all.iter().map(|v| number(*v)).collect(),
        }
    }
}

fn number(v: f64) -> Json {
    // Whole numbers, up to where an `f64` has them all, without a `.0`.
    if v.fract() == 0.0 && v.abs() < 9e15 {
        return (v as i64).into();
    }
    Number::from_f64(v).map_or_else(|| v.to_string().into(), Json::Number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_has_every_value_and_leaves_out_what_is_empty() {
        let record = SourceRecord {
            table: "t".into(),
            key: "1".into(),
            fields: vec![
                ("a".into(), Value::Number(f64::INFINITY)),
                ("b".into(), Value::Numbers(vec![1.0, 0.1])),
                ("c".into(), Value::Text("x\"y".into())),
            ],
            ..Default::default()
        };
        let mut data = SourceData::of("matpower");
        let mut notes = Vec::new();
        data.leave_out(&mut notes, vec![], |n| format!("{n} row(s)"));
        assert!(notes.is_empty() && data.is_empty());
        data.leave_out(&mut notes, vec![record], |n| format!("{n} row(s)"));
        assert_eq!(notes, ["1 row(s)"]);
        let json: Json = serde_json::from_str(&data.to_json("t.m")).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "format": "matpower", "file": "t.m",
                "records": [
                    {"table": "t", "key": "1", "fields": {"a": "inf", "b": [1, 0.1], "c": "x\"y"}}
                ]
            })
        );
    }
}
