use std::collections::BTreeMap;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::base::{
    AttrDef, AttrKind, ClassDef, Element, FastMap, FastSet, FieldValue, TypeRegistry, intern,
};
use crate::difference::{Block, Differences};
use crate::registry::{self, Version};

/// Whether `text` looks like CGMES or NC RDF/XML: near the top it names one
/// of the two CIM namespaces, an NC profile (`https://ap.cim4.eu/`, which a
/// header's `dcterms:conformsTo` names: an NC dataset may be its DCAT header
/// alone) or ENTSO-E reference data (`https://energy.referencedata.eu/`,
/// SKOS/DCAT with no CIM namespace).
pub fn is_cim(text: &str) -> bool {
    let mut end = text.len().min(8192);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    [
        "http://iec.ch/TC57/",
        "https://cim.ucaiug.io/ns#",
        "https://ap.cim4.eu/",
        "https://energy.referencedata.eu/",
    ]
    .iter()
    .any(|marker| head.contains(marker))
}

/// How a dataset's files wrote one field of one class
/// ([`CimDataset::field_forms`]). Each part is the first the files showed;
/// a field written two ways keeps the first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FieldForm {
    /// The field's namespace IRI where it is not the declared one: for a key
    /// the class tables do not declare (`conformsTo` →
    /// `http://purl.org/dc/terms/`), or a declared attribute written in
    /// another namespace (an NC file's `IdentifiedObject.mRID` in CIM100).
    pub ns: Option<&'static str>,
    /// The `rdf:datatype` its literals carried (`dcat:temporalResolution` →
    /// `xsd:duration`).
    pub datatype: Option<&'static str>,
    /// The namespace its references were cut from, when not the document's
    /// own (`#_x`) and not an enumeration's, whose namespace the class table
    /// holds: a `PropertyReference` to `http://iec.ch/TC57/CIM100#Switch.open`
    /// decodes as `Switch.open`.
    pub resource_ns: Option<&'static str>,
}

impl FieldForm {
    fn fill_from(&mut self, other: FieldForm) {
        self.ns = self.ns.or(other.ns);
        self.datatype = self.datatype.or(other.datatype);
        self.resource_ns = self.resource_ns.or(other.resource_ns);
    }
}

#[derive(Clone)]
pub struct CimDataset {
    pub entries: FastMap<String, Element>,
    /// Maps `type_name()` → list of MRIDs of that type. Populated on insert, maintained on merge.
    pub by_type: FastMap<String, Vec<String>>,
    /// How the files wrote each field, by the class of its object
    /// (`type_name()`) and its key, where the class tables cannot tell and the
    /// decoded value no longer shows: what the encoder needs to write the
    /// field back as it was read. By class, because one document may use one
    /// local name in two vocabularies (`dcterms:type` on a dataset,
    /// `prov:type` on an activity).
    pub field_forms: FastMap<(&'static str, &'static str), FieldForm>,
    /// The namespace an object's element was written in, by mRID, where it is
    /// not its class's: a class the decoder found by local name only
    /// (`cim:BoundaryPoint` for CIM100-European's, an NC file's
    /// `cim:PhaseTapChangerLinear` for CGMES's). First file wins.
    pub type_ns: FastMap<String, &'static str>,
    /// The prefix the files bound each namespace to (`qudt` →
    /// `http://qudt.org/schema/qudt/`), for the encoder to reuse. First file
    /// wins.
    pub prefixes: FastMap<&'static str, &'static str>,
    /// Objects of classes no class table knows — reference data's SKOS
    /// concepts, PROV agents, DCAT catalogues — keyed by their identifier as
    /// written: the full IRI of `rdf:about`, `_:` and the `rdf:nodeID` of a
    /// blank node. Kept apart from `entries` so that validation, SPARQL and
    /// every lookup of a CIM object see only CIM objects; the encoder writes
    /// them back ([`crate::convert::dataset_to_xml`]). Their classes come from
    /// [`crate::base::foreign_class`].
    pub foreign: FastMap<String, Element>,
    /// The statements of the difference headers read: a CGMES
    /// `dm:DifferenceModel`'s forward and reverse differences and
    /// preconditions, an NC `dcatcim:DifferenceSet`'s forward and reverse
    /// differences, each read into a dataset of its own. The decoder applies
    /// none of them; [`CimDataset::apply`] does.
    pub differences: Vec<Differences>,
    /// The version of CGMES its objects were read as; `None` where there is no CGMES object
    /// to tell it, as in an NC file. Merging keeps the first, and
    /// [`CimDataset::versions`] has all.
    pub version: Option<&'static Version>,
    /// The other versions of what was merged into it.
    other_versions: Vec<&'static Version>,
}

impl Default for CimDataset {
    fn default() -> Self {
        Self::new()
    }
}

impl CimDataset {
    pub fn new() -> Self {
        Self {
            entries: FastMap::default(),
            by_type: FastMap::default(),
            field_forms: FastMap::default(),
            type_ns: FastMap::default(),
            prefixes: FastMap::default(),
            foreign: FastMap::default(),
            differences: Vec::new(),
            version: None,
            other_versions: Vec::new(),
        }
    }

    /// The classes and attributes its objects are described by.
    pub fn registry(&self) -> &'static TypeRegistry {
        (self.version)
            .and_then(registry::registry)
            .unwrap_or_else(registry::type_registry)
    }

    /// Every version of CGMES its objects were read as: several after a merge of files of
    /// several.
    pub fn versions(&self) -> impl Iterator<Item = &'static Version> {
        self.version
            .into_iter()
            .chain(self.other_versions.iter().copied())
    }

    /// Whether any object was written as CGMES 2.4.15, also where it was read as 3.0
    /// ([`registry::CGMES_2_4`]).
    ///
    /// Told by the objects, not by the namespaces declared: NC files name
    /// CIM16 in their headers, and reference data declares it, to refer to it.
    pub fn is_cgmes_2_4(&self) -> bool {
        let version = &registry::CGMES_2_4;
        self.versions().any(|v| v == version)
            || (self.type_ns.values()).any(|ns| same_ns(ns, version.namespace))
            || self.differences.iter().any(|d| {
                [&d.forward, &d.reverse, &d.preconditions]
                    .iter()
                    .any(|ds| ds.is_cgmes_2_4())
            })
    }

    /// The classes no class table knows, by IRI, and how many objects of each
    /// were read ([`CimDataset::foreign`]). JSON, one profile's XML and
    /// validation leave them out, which a program should say.
    pub fn unknown_classes(&self) -> BTreeMap<&'static str, usize> {
        let mut out = BTreeMap::new();
        for e in self.foreign.values() {
            *out.entry(e.type_name()).or_default() += 1;
        }
        out
    }

    /// Decode an RDF/XML string into a CimDataset, as the version of CGMES its namespaces say.
    pub fn decode_str(content: &str) -> Result<Self, Box<dyn std::error::Error>> {
        Self::decode(content, None)
    }

    /// Decode an RDF/XML string as CGMES 3.0, whichever version it is: objects of 2.4.15 get
    /// 3.0's classes, found by name, and keep their fields as written. Where
    /// a conversion starts.
    pub fn decode_str_as_cgmes_3(content: &str) -> Result<Self, Box<dyn std::error::Error>> {
        Self::decode(content, Some(registry::type_registry()))
    }

    fn decode(
        content: &str,
        reg: Option<&'static TypeRegistry>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut ds = Self::new();
        parse_rdf(content, reg, &mut ds)?;
        Ok(ds)
    }

    /// Decode an RDF/XML file into a CimDataset, as [`CimDataset::decode_str`].
    /// An error names the file, as callers decode many at once.
    pub fn decode_file(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let named = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let content = std::fs::read_to_string(path).map_err(|e| named(&e))?;
        Ok(Self::decode_str(&content).map_err(|e| named(&e))?)
    }

    /// Decode multiple RDF/XML files into a single CimDataset, merging entries with the same MRID.
    pub fn decode_files(paths: &[&Path]) -> Result<Self, Box<dyn std::error::Error>> {
        let mut combined = Self::new();
        for path in paths {
            let file_ds = Self::decode_file(path)?;
            combined.merge(file_ds);
        }
        Ok(combined)
    }

    /// Decode files in parallel using one thread per file, without merging.
    /// Preserves input order. Falls back to sequential decoding for 0–1 paths
    /// to avoid thread-spawn overhead.
    pub fn decode_files_parallel_separate(
        paths: &[&Path],
    ) -> Result<Vec<Self>, Box<dyn std::error::Error>> {
        // wasm32-unknown-unknown compiles `std::thread` and panics when it is used.
        if paths.len() <= 1 || cfg!(target_family = "wasm") {
            return paths.iter().map(|p| Self::decode_file(p)).collect();
        }
        let results: Vec<Result<Self, String>> = std::thread::scope(|s| {
            paths
                .iter()
                .map(|p| s.spawn(|| Self::decode_file(p).map_err(|e| e.to_string())))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|h| h.join().expect("decode thread panicked"))
                .collect()
        });
        results
            .into_iter()
            .collect::<Result<_, String>>()
            .map_err(|e| e.into())
    }

    /// Decode files in parallel using one thread per file, then merge sequentially.
    pub fn decode_files_parallel(paths: &[&Path]) -> Result<Self, Box<dyn std::error::Error>> {
        let datasets = Self::decode_files_parallel_separate(paths)?;
        Ok(datasets
            .into_iter()
            .reduce(|mut a, b| {
                a.merge(b);
                a
            })
            .unwrap_or_default())
    }

    /// Merge another dataset into self, combining objects with the same MRID:
    /// a later scalar wins, reference lists are joined. An object keeps the
    /// class it was first decoded as.
    ///
    /// Where the files type an object differently — an SSH file writing
    /// `cim:Equipment` for what the EQ file wrote as `cim:ACLineSegment` — the
    /// object keeps every type, as the RDF union does ([`Element::types`]),
    /// and its class (and `by_type` bucket) is the most specific, whichever
    /// file came first. Of unrelated classes the first stays the class.
    pub fn merge(&mut self, other: CimDataset) {
        for version in other.versions() {
            if self.version.is_none() {
                self.version = Some(version);
            } else if self.versions().all(|v| v != version) {
                self.other_versions.push(version);
            }
        }
        self.differences.extend(other.differences);
        for (key, form) in other.field_forms {
            self.field_forms.entry(key).or_default().fill_from(form);
        }
        for (mrid, ns) in other.type_ns {
            self.type_ns.entry(mrid).or_insert(ns);
        }
        for (ns, prefix) in other.prefixes {
            self.prefixes.entry(ns).or_insert(prefix);
        }
        for (id, incoming) in other.foreign {
            match self.foreign.get_mut(&id) {
                Some(existing) => existing.merge_from(&incoming),
                None => {
                    self.foreign.insert(id, incoming);
                }
            }
        }
        let reg = self.registry();
        let mut moved: FastMap<&'static str, FastSet<String>> = FastMap::default();
        for (mrid, incoming) in other.entries {
            if let Some(existing) = self.entries.get_mut(&mrid) {
                existing.merge_from(&incoming);
                let old = existing.class();
                let mut changed = false;
                for t in incoming.types() {
                    changed |= existing.add_type(t, reg);
                }
                if changed {
                    moved.entry(old.qualified).or_default().insert(mrid.clone());
                    self.by_type
                        .entry(existing.type_name().to_string())
                        .or_default()
                        .push(mrid);
                }
            } else {
                let type_name = incoming.type_name().to_string();
                self.by_type
                    .entry(type_name)
                    .or_default()
                    .push(mrid.clone());
                self.entries.insert(mrid, incoming);
            }
        }
        // One pass per bucket left, however many of its objects moved.
        for (old, mrids) in moved {
            if let Some(bucket) = self.by_type.get_mut(old) {
                bucket.retain(|m| !mrids.contains(m));
            }
        }
    }

    /// An element of `class` from its JSON form ([`Element::from_json`]), with
    /// the dataset as evidence for what JSON cannot say: whether a field's
    /// string is a reference or text. Where this dataset holds the field on an
    /// object of the same class, it is held the same way — a DCAT header's
    /// undeclared `conformsTo` as a reference, `dcat:version`, which the NC
    /// table declares an association, as the text the data writes. Otherwise
    /// the class table decides, and an undeclared field is text.
    pub fn element_from_json(
        &self,
        class: &'static ClassDef,
        value: &serde_json::Value,
    ) -> Result<Element, String> {
        let reg = self.registry();
        let mut element = Element::from_json(class, reg, value)?;
        let keys: Vec<&'static str> = element.fields().keys().copied().collect();
        for key in keys {
            if let Some(reference) = self.held_as_reference(class.qualified, key) {
                element.retype(key, reference);
            }
        }
        Ok(element)
    }

    /// How objects of class `type_name` hold field `key` in this dataset:
    /// `Some(true)` as a reference, `Some(false)` as text, `None` if none
    /// holds it. The first object found decides.
    fn held_as_reference(&self, type_name: &str, key: &str) -> Option<bool> {
        self.by_type
            .get(type_name)
            .into_iter()
            .flatten()
            .filter_map(|m| self.entries.get(m))
            .find_map(|e| match e.get(key)? {
                FieldValue::Resource(_) | FieldValue::ResourceList(_) => Some(true),
                FieldValue::Text(_) | FieldValue::TextList(_) => Some(false),
            })
            .or_else(|| {
                self.field_forms
                    .get(&(type_name, key))
                    .and_then(|f| f.resource_ns)
                    .map(|_| true)
            })
    }

    /// Insert or replace the element at `mrid`, keeping `by_type` consistent
    /// (including the case where `mrid` already exists under a different type).
    pub fn set(&mut self, mrid: String, element: Element) {
        let new_type = element.type_name().to_string();
        if let Some(old) = self.entries.get(&mrid) {
            let old_type = old.type_name();
            if old_type != new_type
                && let Some(v) = self.by_type.get_mut(old_type)
            {
                v.retain(|m| m != &mrid);
            }
        }
        let already_indexed = self
            .by_type
            .get(&new_type)
            .is_some_and(|v| v.contains(&mrid));
        if !already_indexed {
            self.by_type.entry(new_type).or_default().push(mrid.clone());
        }
        self.entries.insert(mrid, element);
    }

    /// Remove the element at `mrid`, pruning it from `by_type`. Returns the
    /// removed element, or `None` if `mrid` was not present.
    pub fn remove(&mut self, mrid: &str) -> Option<Element> {
        let removed = self.entries.remove(mrid)?;
        if let Some(v) = self.by_type.get_mut(removed.type_name()) {
            v.retain(|m| m != mrid);
        }
        Some(removed)
    }

    /// The objects the files typed with classes of which neither is the
    /// other's ancestor, sorted, each with its types: what a merge of datasets
    /// that disagree about an object leaves ([`CimDataset::merge`] keeps every
    /// type). An SSH file's `cim:Equipment` for an EQ `cim:ACLineSegment` is a
    /// superclass, not a conflict.
    pub fn type_conflicts(&self) -> Vec<(&str, Vec<&'static str>)> {
        let reg = self.registry();
        let related = |a: &ClassDef, b: &ClassDef| {
            reg.chain(a).iter().any(|c| c.qualified == b.qualified)
                || reg.chain(b).iter().any(|c| c.qualified == a.qualified)
        };
        let mut out: Vec<(&str, Vec<&'static str>)> = self
            .entries
            .iter()
            .filter_map(|(mrid, e)| {
                let types: Vec<&'static ClassDef> = e.types().collect();
                let conflict = types
                    .iter()
                    .enumerate()
                    .any(|(i, a)| types[i + 1..].iter().any(|b| !related(a, b)));
                conflict.then(|| (mrid.as_str(), types.iter().map(|c| c.qualified).collect()))
            })
            .collect();
        out.sort_unstable();
        out
    }
}

// --- XML streaming parser ---------------------------------------------------

/// Push an MRID onto its type bucket, allocating the key only when the bucket
/// is new rather than once per element.
fn index(by_type: &mut FastMap<String, Vec<String>>, type_name: &'static str, mrid: String) {
    if let Some(bucket) = by_type.get_mut(type_name) {
        bucket.push(mrid);
    } else {
        by_type.insert(type_name.to_string(), vec![mrid]);
    }
}

type Table = FastMap<&'static str, &'static ClassDef>;

/// The document's `xmlns` bindings, resolved once to dispatch tables.
///
/// Resolving a prefix per element rather than a namespace IRI is what keeps
/// this cheap: prefixes are two to four bytes, IRIs are thirty-odd, and a
/// document binds a handful of them and then repeats them on every element.
#[derive(Default, Clone)]
struct Scope {
    /// Prefix → its namespace IRI (interned) and that namespace's table.
    prefixes: Vec<(Vec<u8>, &'static str, Option<&'static Table>)>,
    default: Option<&'static Table>,
    default_ns: &'static str,
}

impl Scope {
    /// Collect `xmlns:*` and `xmlns` declarations from an element.
    fn absorb(&mut self, e: &BytesStart, reg: &'static TypeRegistry) {
        for attr in e.attributes().flatten() {
            let key = attr.key.as_ref();
            let Some(rest) = key.strip_prefix(b"xmlns".as_slice()) else {
                continue;
            };
            let Ok(ns) = std::str::from_utf8(&attr.value) else {
                continue;
            };
            // A namespace written without its delimiter still names the same vocabulary.
            let table = reg.ns_table(ns).or_else(|| {
                if ns.ends_with('#') || ns.ends_with('/') {
                    None
                } else {
                    reg.ns_table(&format!("{ns}#"))
                }
            });
            let ns = intern(ns);
            match rest.strip_prefix(b":".as_slice()) {
                Some(prefix) => {
                    let prefix = prefix.to_vec();
                    match self.prefixes.iter_mut().find(|(k, _, _)| *k == prefix) {
                        Some(slot) => (slot.1, slot.2) = (ns, table),
                        None => self.prefixes.push((prefix, ns, table)),
                    }
                }
                None if rest.is_empty() => (self.default, self.default_ns) = (table, ns),
                None => {}
            }
        }
    }

    fn table(&self, prefix: Option<&[u8]>) -> Option<&'static Table> {
        match prefix {
            None => self.default,
            Some(p) => self
                .prefixes
                .iter()
                .find(|(k, _, _)| k.as_slice() == p)
                .and_then(|(_, _, t)| *t),
        }
    }

    /// The namespace IRI `prefix` is bound to, `""` if none.
    fn ns(&self, prefix: Option<&[u8]>) -> &'static str {
        match prefix {
            None => self.default_ns,
            Some(p) => self
                .prefixes
                .iter()
                .find(|(k, _, _)| k.as_slice() == p)
                .map_or("", |(_, ns, _)| ns),
        }
    }
}

/// What an object element's attributes say about it.
struct Subject {
    /// A CIM object's key: the text after the last `#` of `rdf:about` or
    /// `rdf:ID`, an IRI without one whole; `_:` and the label of a blank node.
    mrid: String,
    /// A foreign object's key ([`CimDataset::foreign`]): `rdf:about` as
    /// written (less a leading `#`), `rdf:ID`, or `_:` and the `rdf:nodeID`.
    id: String,
    /// The element only describes the object (`rdf:about`, no `rdf:ID`).
    described: bool,
    has_xmlns: bool,
}

/// One pass over an element's attributes, yielding what the parser needs.
/// Scanning twice costs more than the nested-`xmlns` case it would serve,
/// because every element pays for it and almost none declare one.
fn scan_attrs(e: &BytesStart) -> Result<Subject, Box<dyn std::error::Error>> {
    let mut subject = Subject {
        mrid: String::new(),
        id: String::new(),
        described: false,
        has_xmlns: false,
    };
    let mut defined = false;
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref();
        if key == b"rdf:about" || key == b"rdf:ID" {
            let value = std::str::from_utf8(&attr.value)?;
            subject.mrid = strip_fragment(value);
            subject.id = value.strip_prefix('#').unwrap_or(value).to_string();
            subject.described |= key == b"rdf:about";
            defined |= key == b"rdf:ID";
        } else if key == b"rdf:nodeID" {
            subject.mrid = format!("_:{}", std::str::from_utf8(&attr.value)?);
            subject.id = subject.mrid.clone();
        } else if key.starts_with(b"xmlns") {
            subject.has_xmlns = true;
        }
    }
    subject.described &= !defined;
    Ok(subject)
}

/// The object an element starts: of its class when a table knows it, else a
/// foreign object (`true`) of a class named by the element; and the
/// namespace the element was written in, when it is not the class's. `None`
/// for an element with no identifier, which nothing can refer to.
fn object(
    scope: &Scope,
    reg: &'static TypeRegistry,
    e: &BytesStart,
    subject: Subject,
) -> Result<Option<(Element, bool, Option<&'static str>)>, Box<dyn std::error::Error>> {
    if subject.id.is_empty() {
        return Ok(None);
    }
    let name = e.name();
    let (prefix, local) = split_qname(name.as_ref());
    let ns = scope.ns(prefix);
    let (mut element, foreign) = match resolve(scope, reg, name.as_ref())? {
        Some(class) => (Element::new(class, subject.mrid), false),
        None => (
            Element::new(
                crate::base::foreign_class(ns, std::str::from_utf8(local)?),
                subject.id,
            ),
            true,
        ),
    };
    if subject.described {
        element.mark_described();
    }
    let written = (!ns.is_empty() && !same_ns(element.type_ns(), ns)).then_some(ns);
    Ok(Some((element, foreign, written)))
}

/// Whether two namespace IRIs name the same vocabulary: a document may write
/// one without its trailing `#`, which the decoder's tables accept.
pub(crate) fn same_ns(a: &str, b: &str) -> bool {
    a == b || a.strip_suffix('#') == Some(b) || b.strip_suffix('#') == Some(a)
}

/// Add a decoded object to the dataset, a foreign one apart.
fn store(ds: &mut CimDataset, element: Element, foreign: bool, written: Option<&'static str>) {
    if let Some(ns) = written
        && !foreign
        && !element.mrid().is_empty()
    {
        ds.type_ns.entry(element.mrid().to_string()).or_insert(ns);
    }
    if foreign {
        ds.foreign.insert(element.mrid().to_string(), element);
    } else if !element.mrid().is_empty() {
        index(
            &mut ds.by_type,
            element.type_name(),
            element.mrid().to_string(),
        );
        ds.entries.insert(element.mrid().to_string(), element);
    }
}

/// Split a qualified name into its prefix and local part.
fn split_qname(raw: &[u8]) -> (Option<&[u8]>, &[u8]) {
    match raw.iter().position(|b| *b == b':') {
        Some(i) => (Some(&raw[..i]), &raw[i + 1..]),
        None => (None, raw),
    }
}

/// Resolve an element name to its class.
///
/// The namespace wins when the document binds one we know. Otherwise we fall
/// back to the bare local name, which is what every pre-namespace release did:
/// real files bind prefixes we do not expect (one CGMES test file binds the
/// ModelDescription IRI to `mdc`), and write elements under a namespace their
/// class was not declared in (`<cim:BoundaryPoint>` where `BoundaryPoint` is
/// declared in `CIM100-European#`). The fallback is therefore per element, not
/// per document.
fn resolve(
    scope: &Scope,
    reg: &'static TypeRegistry,
    raw: &[u8],
) -> Result<Option<&'static ClassDef>, Box<dyn std::error::Error>> {
    let (prefix, local_bytes) = split_qname(raw);
    let local = std::str::from_utf8(local_bytes)?;
    if let Some(class) = scope.table(prefix).and_then(|t| t.get(local)) {
        return Ok(Some(*class));
    }
    Ok(reg.bare().get(local).copied())
}

/// Parse an RDF/XML string into a CimDataset, with the given registry or the one its root
/// element's namespaces call for.
fn parse_rdf(
    content: &str,
    reg: Option<&'static TypeRegistry>,
    ds: &mut CimDataset,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut reader = Reader::from_str(content);
    parse_events(&mut reader, reg, ds, Scope::default(), false)
}

/// The namespaces an element declares.
fn namespaces(e: &BytesStart) -> Vec<String> {
    e.attributes()
        .flatten()
        .filter(|a| a.key.as_ref().starts_with(b"xmlns"))
        .filter_map(|a| String::from_utf8(a.value.into_owned()).ok())
        .collect()
}

/// The version `ds` was read as with `reg`: none if it holds no CGMES object.
fn version_read(ds: &CimDataset, reg: &TypeRegistry) -> Option<&'static Version> {
    let cgmes = (ds.by_type.keys()).any(|t| !t.contains(':'));
    cgmes.then(|| reg.version())
}

/// Which statements of a difference header a field holds: the key of a
/// CGMES `dm:DifferenceModel`'s or an NC `dcatcim:DifferenceSet`'s field.
fn block_of(key: &str) -> Option<Block> {
    match key.rsplit('.').next()? {
        "forwardDifferences" | "forwardDifference" => Some(Block::Forward),
        "reverseDifferences" | "reverseDifference" => Some(Block::Reverse),
        "preconditions" => Some(Block::Preconditions),
        _ => None,
    }
}

/// Read objects into `ds` from `reader`: a whole document, or, with `block`,
/// the statements of one difference block (`rdf:parseType="Statements"`),
/// whose start tag was just read, up to its end tag. A block's objects are
/// one level deeper than a document's, so it is read as if it were the
/// document's root, in the namespaces its document declared.
fn parse_events(
    reader: &mut Reader<&[u8]>,
    given: Option<&'static TypeRegistry>,
    ds: &mut CimDataset,
    mut scope: Scope,
    block: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut reg = given.unwrap_or_else(registry::type_registry);
    let mut buf = Vec::new();

    let mut depth: u32 = u32::from(block);
    // Whether the document's root element was seen.
    let mut root = block;
    // The differences of the header being read, once one of its fields holds statements.
    let mut differences: Option<Differences> = None;
    // Outer scope parked while a nested `xmlns` override is in effect.
    let mut nested: Option<Scope> = None;
    // Resolved at the element's start tag, so an unregistered element never
    // accumulates fields.
    let mut current: Option<Element> = None;
    // `current` is an object of a class no table knows ([`CimDataset::foreign`]).
    let mut current_foreign = false;
    // The namespace `current` was written in, when not its class's.
    let mut current_ns: Option<&'static str> = None;
    // The attributes `current`'s class declares, which supply most field keys.
    let mut declared: Option<&'static FastMap<&'static str, &'static AttrDef>> = None;
    let mut pending_key: Option<&'static str> = None;
    // The `xml:lang` of the field element whose text comes next.
    let mut pending_lang: Option<String> = None;
    // The literal field's text so far. Stored at its end tag, as written —
    // untrimmed, and empty for `<cim:X></cim:X>` — since a comment or CDATA
    // section splits it into several events.
    let mut pending_text = String::new();
    // A field element's key as stored — the class table's id when the class
    // declares it, else the interned name — and its attributes. What the key
    // and value lose of how it was written goes to `field_forms`: an
    // undeclared key's namespace, a datatype, the namespace a reference was
    // cut from.
    let field = |declared: Option<&'static FastMap<&'static str, &'static AttrDef>>,
                 class: &'static str,
                 e: &BytesStart,
                 scope: &Scope,
                 forms: &mut FastMap<(&'static str, &'static str), FieldForm>|
     -> Result<(&'static str, FieldAttrs), Box<dyn std::error::Error>> {
        let name = e.name();
        let (prefix, local_bytes) = split_qname(name.as_ref());
        let local = std::str::from_utf8(local_bytes)?;
        let attr = declared.and_then(|d| d.get(local));
        let key = attr.map_or_else(|| intern(local), |a| a.id);
        let attrs = field_attrs(e.attributes())?;
        let ns = scope.ns(prefix);
        let undeclared_ns =
            (!ns.is_empty() && attr.is_none_or(|a| !same_ns(a.ns, ns))).then_some(ns);
        let resource_ns = attrs
            .resource_ns
            .filter(|_| attr.is_none_or(|a| a.kind != AttrKind::Enum));
        if undeclared_ns.is_some() || attrs.datatype.is_some() || resource_ns.is_some() {
            forms.entry((class, key)).or_default().fill_from(FieldForm {
                ns: undeclared_ns,
                datatype: attrs.datatype,
                resource_ns,
            });
        }
        Ok((key, attrs))
    };

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                depth += 1;

                match depth {
                    1 => {
                        root = true;
                        if given.is_none() {
                            let bound = namespaces(e);
                            let bound: Vec<&str> = bound.iter().map(String::as_str).collect();
                            reg = registry::for_namespaces(&bound);
                        }
                        scope.absorb(e, reg);
                        for (prefix, ns, _) in &scope.prefixes {
                            if let Ok(prefix) = std::str::from_utf8(prefix) {
                                ds.prefixes.entry(ns).or_insert_with(|| intern(prefix));
                            }
                        }
                    }
                    2 => {
                        // Every CGMES and NC file declares its namespaces on the
                        // root, but a nested redeclaration is legal RDF/XML, so
                        // honour one when it appears. The End arm restores the
                        // outer scope.
                        let subject = scan_attrs(e)?;
                        if subject.has_xmlns {
                            let mut inner = Scope {
                                prefixes: scope.prefixes.clone(),
                                default: scope.default,
                                default_ns: scope.default_ns,
                            };
                            inner.absorb(e, reg);
                            nested = Some(std::mem::replace(&mut scope, inner));
                        }

                        (current, current_foreign, current_ns) =
                            match object(&scope, reg, e, subject)? {
                                Some((element, foreign, written)) => {
                                    (Some(element), foreign, written)
                                }
                                None => (None, false, None),
                            };
                        declared = current.as_ref().and_then(|c| reg.declared(c.class()));
                    }
                    3 => {
                        if let Some(element) = current.as_mut() {
                            let (key, attrs) = field(
                                declared,
                                element.type_name(),
                                e,
                                &scope,
                                &mut ds.field_forms,
                            )?;
                            if attrs.nodes
                                && let Some(which) = block_of(key)
                            {
                                // A difference header's statements: objects of their own,
                                // read up to the block's end tag, which closes this field.
                                let found = differences
                                    .get_or_insert_with(|| Differences::new(element.mrid()));
                                parse_events(
                                    reader,
                                    Some(reg),
                                    found.block_mut(which),
                                    scope.clone(),
                                    true,
                                )?;
                                depth -= 1;
                                buf.clear();
                                continue;
                            }
                            if let Some(res) = attrs.resource {
                                element.add_field(key, FieldValue::Resource(res));
                            } else if !attrs.nodes {
                                pending_key = Some(key);
                                pending_lang = attrs.lang;
                                pending_text.clear();
                            }
                        }
                    }
                    // A child element: the field holds statements or XML
                    // (`rdf:parseType`), not a literal.
                    _ => pending_key = None,
                }
            }

            Ok(Event::Empty(ref e)) => {
                match depth {
                    0 => root = true,
                    1 => {
                        // Top-level self-closing element: <cim:Foo rdf:ID="x" />
                        // It can carry its own xmlns; with no children there is
                        // nothing to restore afterwards, so resolve against a
                        // throwaway scope.
                        let subject = scan_attrs(e)?;
                        let local_scope = if subject.has_xmlns {
                            let mut inner = Scope {
                                prefixes: scope.prefixes.clone(),
                                default: scope.default,
                                default_ns: scope.default_ns,
                            };
                            inner.absorb(e, reg);
                            Some(inner)
                        } else {
                            None
                        };
                        let active = local_scope.as_ref().unwrap_or(&scope);
                        if let Some((element, foreign, written)) = object(active, reg, e, subject)?
                        {
                            store(ds, element, foreign, written);
                        }
                    }
                    2 => {
                        // Self-closing field element within the current type
                        // block: a reference, or else an empty literal.
                        if let Some(element) = current.as_mut() {
                            let (key, attrs) = field(
                                declared,
                                element.type_name(),
                                e,
                                &scope,
                                &mut ds.field_forms,
                            )?;
                            if attrs.nodes
                                && let Some(which) = block_of(key)
                            {
                                // An empty statements block: no statements, but the block is there.
                                differences
                                    .get_or_insert_with(|| Differences::new(element.mrid()))
                                    .block_mut(which);
                            } else if let Some(res) = attrs.resource {
                                element.add_field(key, FieldValue::Resource(res));
                            } else if !attrs.nodes {
                                element.add_field(key, FieldValue::Text(String::new()));
                                if let Some(lang) = attrs.lang {
                                    element.add_lang(key, &lang);
                                }
                            }
                        }
                    }
                    _ => pending_key = None,
                }
            }

            Ok(Event::Text(ref e)) if depth == 3 && pending_key.is_some() => {
                pending_text.push_str(&e.unescape()?);
            }

            Ok(Event::CData(ref e)) if depth == 3 && pending_key.is_some() => {
                pending_text.push_str(std::str::from_utf8(e)?);
            }

            Ok(Event::End(_)) => {
                if depth == 3
                    && let (Some(element), Some(key)) = (current.as_mut(), pending_key.take())
                {
                    element.add_field(key, FieldValue::Text(std::mem::take(&mut pending_text)));
                    if let Some(lang) = pending_lang.take() {
                        element.add_lang(key, &lang);
                    }
                }
                if depth == 2 {
                    pending_key = None;
                    pending_lang = None;
                    if let Some(element) = current.take() {
                        store(ds, element, current_foreign, current_ns.take());
                    }
                    if let Some(found) = differences.take() {
                        ds.differences.push(found);
                    }
                    if let Some(outer) = nested.take() {
                        scope = outer;
                    }
                }
                depth = depth.saturating_sub(1);
                // A difference block's end tag: its statements are read.
                if block && depth == 0 {
                    break;
                }
            }

            Ok(Event::Eof) if block => return Err("a difference block is not closed".into()),
            // quick-xml ends a document that was cut off like a whole one. Its
            // objects so far would pass for the model.
            Ok(Event::Eof) if depth > 0 => {
                return Err(match &current {
                    Some(e) => format!("incomplete XML: it ends within object {}", e.mrid()),
                    None => "incomplete XML: it ends before its root element is closed".into(),
                }
                .into());
            }
            Ok(Event::Eof) if !root => return Err("no XML: it has no root element".into()),
            Ok(Event::Eof) => break,
            Err(e) => return Err(Box::new(e)),
            _ => {}
        }
        buf.clear();
    }

    ds.version = version_read(ds, reg);
    Ok(())
}

// --- helpers ----------------------------------------------------------------

/// Strip the fragment from a URI, e.g. "http://example.com#foo" → "foo".
///
/// An IRI whose fragment is empty names a vocabulary, not an object
/// (`dcterms:conformsTo rdf:resource="http://iec.ch/TC57/CIM100#"`), and is
/// kept whole: stripped, it was the empty string, which no encoder can write
/// back.
fn strip_fragment(s: &str) -> String {
    match s.rfind('#') {
        Some(i) if i + 1 == s.len() && i > 0 => s.to_string(),
        Some(i) => s[i + 1..].to_string(),
        None => s.to_string(),
    }
}

/// What a field element's attributes say about its value.
struct FieldAttrs {
    /// `rdf:resource`, as [`strip_fragment`] keeps it.
    resource: Option<String>,
    /// The part of `rdf:resource` that was cut off, when the IRI has one
    /// before its `#` (not a reference into the document itself).
    resource_ns: Option<&'static str>,
    lang: Option<String>,
    datatype: Option<&'static str>,
    /// Its `rdf:parseType` makes its content nodes rather than a literal
    /// (`Resource`, `Collection`, a difference model's `Statements`; not
    /// `Literal`).
    nodes: bool,
}

/// A field element's attributes, in one pass.
fn field_attrs(
    attrs: quick_xml::events::attributes::Attributes<'_>,
) -> Result<FieldAttrs, Box<dyn std::error::Error>> {
    let mut out = FieldAttrs {
        resource: None,
        resource_ns: None,
        lang: None,
        datatype: None,
        nodes: false,
    };
    for attr in attrs.flatten() {
        match attr.key.as_ref() {
            b"rdf:resource" => {
                let iri = std::str::from_utf8(&attr.value)?;
                let kept = strip_fragment(iri);
                if kept.len() < iri.len() && kept.len() + 1 < iri.len() {
                    out.resource_ns = Some(intern(&iri[..iri.len() - kept.len()]));
                }
                out.resource = Some(kept);
            }
            b"rdf:nodeID" => {
                out.resource = Some(format!("_:{}", std::str::from_utf8(&attr.value)?))
            }
            b"xml:lang" => out.lang = Some(std::str::from_utf8(&attr.value)?.to_string()),
            b"rdf:datatype" => out.datatype = Some(intern(std::str::from_utf8(&attr.value)?)),
            b"rdf:parseType" => out.nodes = attr.value.as_ref() != b"Literal",
            _ => {}
        }
    }
    Ok(out)
}
