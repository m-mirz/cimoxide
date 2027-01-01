use std::path::{Path, PathBuf};

use pyo3::exceptions::{PyKeyError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

use cimmodel::{CimDataset, Element};

fn map_err<E: std::fmt::Display>(e: E) -> PyErr {
    PyRuntimeError::new_err(e.to_string())
}

fn entry_to_python(py: Python<'_>, entry: &Element) -> PyResult<PyObject> {
    let mut val = entry.to_json_value();
    if let Some(obj) = val.as_object_mut() {
        obj.insert("_type".to_string(), entry.type_name().into());
    }
    pythonize::pythonize(py, &val)
        .map(|b| b.unbind())
        .map_err(|e| PyRuntimeError::new_err(e.to_string()))
}

/// An iterator over the MRIDs in a CimDataset.
#[pyclass]
struct PyCimDatasetIter {
    mrids: std::vec::IntoIter<String>,
}

#[pymethods]
impl PyCimDatasetIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(mut slf: PyRefMut<'_, Self>) -> Option<String> {
        slf.mrids.next()
    }
}

/// A parsed CGMES dataset, keyed by MRID.
///
/// Obtain via `CimDataset.decode_file`, `decode_files`, or `decode_str`.
/// Each element is returned as a plain Python `dict` with a `"_type"` key and
/// one entry per CIM attribute (snake_case field names, values matching the
/// JSON serialization of the Rust structs).
#[pyclass]
pub struct PyCimDataset {
    inner: std::sync::Mutex<Inner>,
}

/// The dataset plus its lazily built SPARQL view.
///
/// Both live under one mutex: a second lock for the store would let `query()`
/// and the mutators acquire the two in opposite orders.
struct Inner {
    ds: CimDataset,
    /// Built on the first `query()`, cleared by anything that mutates `ds`.
    #[cfg(feature = "sparql")]
    store: Option<cimsparql::CimStore>,
}

impl Inner {
    fn new(ds: CimDataset) -> Self {
        Self {
            ds,
            #[cfg(feature = "sparql")]
            store: None,
        }
    }

    /// Drop the cached SPARQL view. Every mutator must call this.
    fn invalidate(&mut self) {
        #[cfg(feature = "sparql")]
        {
            self.store = None;
        }
    }
}

/// Read-only access to the dataset, so the many `self.lock()?.entries` style
/// call sites need no change.
///
/// `DerefMut` is deliberately *not* implemented: every mutating call site must
/// name `guard.ds` explicitly, which forces it to also decide what happens to
/// `guard.store`. Forgetting to invalidate is then a compile error rather than
/// stale query results.
impl std::ops::Deref for Inner {
    type Target = CimDataset;

    fn deref(&self) -> &CimDataset {
        &self.ds
    }
}

impl PyCimDataset {
    fn lock(&self) -> PyResult<std::sync::MutexGuard<'_, Inner>> {
        self.inner.lock().map_err(|e| map_err(e.to_string()))
    }
}

#[pymethods]
impl PyCimDataset {
    /// Parse a single CGMES RDF/XML file. Releases the GIL while parsing.
    #[staticmethod]
    fn decode_file(py: Python<'_>, path: PathBuf) -> PyResult<Self> {
        let ds = py
            .allow_threads(|| CimDataset::decode_file(&path).map_err(|e| e.to_string()))
            .map_err(map_err)?;
        Ok(Self {
            inner: std::sync::Mutex::new(Inner::new(ds)),
        })
    }

    /// Parse multiple CGMES RDF/XML files, merging them into one dataset.
    /// The files are parsed in parallel, one thread each, without the GIL.
    #[staticmethod]
    fn decode_files(py: Python<'_>, paths: Vec<PathBuf>) -> PyResult<Self> {
        let path_refs: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();
        let ds = py
            .allow_threads(|| {
                CimDataset::decode_files_parallel(&path_refs).map_err(|e| e.to_string())
            })
            .map_err(map_err)?;
        Ok(Self {
            inner: std::sync::Mutex::new(Inner::new(ds)),
        })
    }

    /// Parse CGMES RDF/XML from a string. Releases the GIL while parsing.
    #[staticmethod]
    fn decode_str(py: Python<'_>, content: &str) -> PyResult<Self> {
        let ds = py
            .allow_threads(|| CimDataset::decode_str(content).map_err(|e| e.to_string()))
            .map_err(map_err)?;
        Ok(Self {
            inner: std::sync::Mutex::new(Inner::new(ds)),
        })
    }

    /// Merge another dataset into this one (other becomes empty after the call).
    ///
    /// Scalar fields: last-wins. ResourceList fields: union.
    /// Do not pass the same object as both self and other.
    fn merge(&self, py: Python<'_>, other: Py<PyCimDataset>) -> PyResult<()> {
        let other_ds = {
            let borrowed = other.borrow(py);
            let mut guard = borrowed.lock()?;
            // `other` is emptied, so its SPARQL view is stale too.
            guard.invalidate();
            std::mem::replace(&mut guard.ds, CimDataset::new())
        };
        let mut guard = self.lock()?;
        guard.ds.merge(other_ds);
        guard.invalidate();
        Ok(())
    }

    /// Release the cached SPARQL store built by `query()`.
    ///
    /// The store roughly doubles a dataset's resident memory and is otherwise
    /// held until the dataset itself is dropped. The next `query()` rebuilds
    /// it. A no-op if no query has run.
    #[cfg(feature = "sparql")]
    fn drop_sparql_store(&self) -> PyResult<()> {
        self.lock()?.invalidate();
        Ok(())
    }

    fn __len__(&self) -> PyResult<usize> {
        Ok(self.lock()?.entries.len())
    }

    fn __contains__(&self, mrid: &str) -> PyResult<bool> {
        Ok(self.lock()?.entries.contains_key(mrid))
    }

    /// Return the element dict for the given MRID. Raises `KeyError` if not found.
    fn __getitem__(&self, py: Python<'_>, mrid: &str) -> PyResult<PyObject> {
        let ds = self.lock()?;
        match ds.entries.get(mrid) {
            Some(entry) => entry_to_python(py, entry),
            None => Err(PyKeyError::new_err(mrid.to_string())),
        }
    }

    /// Insert or replace the element at `mrid`.
    ///
    /// `value` must be a dict shaped like the ones returned by `__getitem__`: a
    /// `"_type"` key naming a known CIM class, plus attribute keys. Raises
    /// `ValueError` if `"_type"` is missing or not a recognized CIM type.
    /// Whether a string is a reference or text follows how the dataset holds
    /// that attribute on objects of the same class (a DCAT header's
    /// `conformsTo` is a reference, its `dcat:version` text), else the class
    /// table; an attribute neither knows is text.
    fn __setitem__(&self, py: Python<'_>, mrid: String, value: Py<PyAny>) -> PyResult<()> {
        let json_val: serde_json::Value =
            pythonize::depythonize(value.bind(py)).map_err(map_err)?;
        let type_name = json_val
            .get("_type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| PyValueError::new_err("element dict missing \"_type\" key"))?
            .to_string();
        let reg = cimmodel::registry::type_registry();
        let class = reg
            .by_type_name(&type_name)
            .ok_or_else(|| PyValueError::new_err(format!("unknown CIM type \"{type_name}\"")))?;
        let mut guard = self.lock()?;
        let element = guard
            .ds
            .element_from_json(class, &json_val)
            .map_err(PyValueError::new_err)?;
        guard.ds.set(mrid, element);
        guard.invalidate();
        Ok(())
    }

    /// Remove the element at `mrid`. Raises `KeyError` if not found.
    fn __delitem__(&self, mrid: &str) -> PyResult<()> {
        let mut guard = self.lock()?;
        match guard.ds.remove(mrid) {
            Some(_) => {
                guard.invalidate();
                Ok(())
            }
            None => Err(PyKeyError::new_err(mrid.to_string())),
        }
    }

    /// Iterate over all MRIDs in the dataset.
    fn __iter__(slf: PyRef<'_, Self>) -> PyResult<PyCimDatasetIter> {
        let mrids: Vec<String> = slf.lock()?.entries.keys().cloned().collect();
        Ok(PyCimDatasetIter {
            mrids: mrids.into_iter(),
        })
    }

    /// Return the element dict for the given MRID, or `None` if not found.
    fn get(&self, py: Python<'_>, mrid: &str) -> PyResult<Option<PyObject>> {
        let ds = self.lock()?;
        match ds.entries.get(mrid) {
            Some(entry) => Ok(Some(entry_to_python(py, entry)?)),
            None => Ok(None),
        }
    }

    /// Return all MRIDs as a list.
    fn mrids(&self) -> PyResult<Vec<String>> {
        Ok(self.lock()?.entries.keys().cloned().collect())
    }

    /// The MRIDs of the objects this dataset defines (`rdf:ID`), as opposed to
    /// only describing objects another dataset defines (`rdf:about`). After a
    /// merge, an object is defined if any merged file defined it.
    fn defined_mrids(&self) -> PyResult<Vec<String>> {
        let ds = self.lock()?;
        Ok(ds
            .entries
            .iter()
            .filter(|(_, e)| e.defined())
            .map(|(m, _)| m.clone())
            .collect())
    }

    /// Every type the files wrote `mrid` under: its class first, then any other
    /// a merged file used (an SSH file's `Equipment` for an EQ
    /// `ACLineSegment`). Raises `KeyError` if not found.
    fn types(&self, mrid: &str) -> PyResult<Vec<String>> {
        let ds = self.lock()?;
        let entry = ds
            .entries
            .get(mrid)
            .ok_or_else(|| PyKeyError::new_err(mrid.to_string()))?;
        Ok(entry.types().map(|c| c.qualified.to_string()).collect())
    }

    /// The objects merged files typed with unrelated classes (neither an
    /// ancestor of the other), as `[(mrid, [types])]`, sorted.
    fn type_conflicts(&self) -> PyResult<Vec<(String, Vec<String>)>> {
        let ds = self.lock()?;
        Ok(ds
            .type_conflicts()
            .into_iter()
            .map(|(m, t)| (m.to_string(), t.into_iter().map(str::to_string).collect()))
            .collect())
    }

    /// Return a `dict[str, list[str]]` mapping type names to lists of MRIDs.
    ///
    /// No elements are deserialized, but the whole index is copied out: one
    /// Python `str` per MRID in the dataset, across every type. To count a
    /// single type, use `count_type` instead — it copies nothing.
    fn by_type(&self, py: Python<'_>) -> PyResult<PyObject> {
        let ds = self.lock()?;
        let dict = PyDict::new(py);
        for (type_name, mrids) in &ds.by_type {
            dict.set_item(type_name, mrids)?;
        }
        Ok(dict.into_any().unbind())
    }

    /// Return the number of elements of the given CIM type (0 if unknown).
    ///
    /// An O(1) index lookup that copies nothing into Python — use this instead
    /// of `len(ds.by_type()[name])`, which materialises the entire index.
    fn count_type(&self, type_name: &str) -> PyResult<usize> {
        let ds = self.lock()?;
        Ok(ds.by_type.get(type_name).map_or(0, |mrids| mrids.len()))
    }

    /// Return a list of element dicts for all objects of the given CIM type name.
    ///
    /// Example: `ds.get_type("ACLineSegment")` → `[{"_type": "ACLineSegment", "ACLineSegment.r": "0.12", ...}, ...]`
    fn get_type(&self, py: Python<'_>, type_name: &str) -> PyResult<Vec<PyObject>> {
        let ds = self.lock()?;
        let mrids = ds.by_type.get(type_name).cloned().unwrap_or_default();
        let mut result = Vec::with_capacity(mrids.len());
        for mrid in &mrids {
            if let Some(entry) = ds.entries.get(mrid) {
                result.push(entry_to_python(py, entry)?);
            }
        }
        Ok(result)
    }

    /// Return all entries as a `dict[str, dict]` (MRID → element dict).
    ///
    /// This deserializes every element — prefer `get_type` or `__getitem__` for
    /// partial access.
    fn entries(&self, py: Python<'_>) -> PyResult<PyObject> {
        let ds = self.lock()?;
        let dict = PyDict::new(py);
        for (mrid, entry) in &ds.entries {
            dict.set_item(mrid, entry_to_python(py, entry)?)?;
        }
        Ok(dict.into_any().unbind())
    }

    /// Objects of classes no CIM class table knows — reference data's SKOS
    /// concepts, PROV agents, DCAT catalogues — as a `dict[str, dict]` keyed by
    /// identifier as written (a full IRI, or `_:` and a blank node's label).
    /// `_type` is the class IRI. They are not in `entries()` and not validated.
    fn foreign(&self, py: Python<'_>) -> PyResult<PyObject> {
        let ds = self.lock()?;
        let dict = PyDict::new(py);
        for (id, entry) in &ds.foreign {
            dict.set_item(id, entry_to_python(py, entry)?)?;
        }
        Ok(dict.into_any().unbind())
    }

    /// Encode the whole dataset as RDF/XML: CGMES elements, then NC elements
    /// and `foreign()` objects as they were read.
    fn to_xml(&self) -> PyResult<String> {
        let ds = self.lock()?;
        cimmodel::convert::dataset_to_xml(&ds).map_err(map_err)
    }

    /// Encode this dataset as one profile's RDF/XML text: a CGMES profile
    /// (`"EQ"`, `"SSH"`, …) or an NC one (`"CO"`, `"AE"`, …).
    ///
    /// Only elements/fields the profile exchanges are emitted, with the
    /// dataset's own header for the profile when it has one (`md:FullModel`
    /// for CGMES, `dcat:Dataset` for NC), else a synthesized one. An unknown
    /// profile code raises `RuntimeError`.
    fn to_xml_for_profile(&self, profile: &str) -> PyResult<String> {
        let ds = self.lock()?;
        cimmodel::convert::dataset_to_xml_for_profile(&ds, profile).map_err(map_err)
    }

    /// Run a SPARQL 1.1 query over this dataset.
    ///
    /// The first call materialises the dataset into an in-memory RDF graph and
    /// caches it; later calls reuse that graph, so the first query is far more
    /// expensive than the rest. The cache is dropped whenever the dataset is
    /// mutated (`__setitem__`, `__delitem__`, `merge`) and can be released
    /// explicitly with `drop_sparql_store()` - it roughly doubles the dataset's
    /// resident memory.
    ///
    /// The CGMES namespaces (`cim:`, `eu:`, `md:`, `dm:`, `rdf:`) and `xsd:`
    /// are pre-bound.
    ///
    /// Returns a list of dicts for SELECT, a bool for ASK, and a list of
    /// `(subject, predicate, object)` string triples for CONSTRUCT/DESCRIBE.
    #[cfg(feature = "sparql")]
    fn query(&self, py: Python<'_>, sparql: &str) -> PyResult<PyObject> {
        use cimsparql::QueryResults;

        let mut guard = self.lock()?;
        if guard.store.is_none() {
            // Materialisation is the expensive part and needs no interpreter,
            // so let other Python threads run while it happens.
            let ds = &guard.ds;
            let store = py
                .allow_threads(|| cimsparql::CimStore::from_dataset(ds))
                .map_err(map_err)?;
            guard.store = Some(store);
        }
        let store = guard
            .store
            .as_ref()
            .expect("store was just populated above");
        match store.query(sparql).map_err(map_err)? {
            QueryResults::Boolean(b) => Ok(b.into_pyobject(py)?.to_owned().unbind().into()),
            QueryResults::Solutions(solutions) => {
                let variables: Vec<String> = solutions
                    .variables()
                    .iter()
                    .map(|v| v.as_str().to_string())
                    .collect();
                let rows = PyList::empty(py);
                for solution in solutions {
                    let solution = solution.map_err(map_err)?;
                    let row = PyDict::new(py);
                    for name in &variables {
                        if let Some(term) = solution.get(name.as_str()) {
                            row.set_item(name, term_to_string(term))?;
                        }
                    }
                    rows.append(row)?;
                }
                Ok(rows.into())
            }
            QueryResults::Graph(triples) => {
                let rows = PyList::empty(py);
                for triple in triples {
                    let t = triple.map_err(map_err)?;
                    rows.append((
                        node_to_string(&t.subject),
                        t.predicate.as_str().to_string(),
                        term_to_string(&t.object),
                    ))?;
                }
                Ok(rows.into())
            }
        }
    }

    /// Encode and write one RDF/XML file per profile into `dir`.
    ///
    /// Creates `dir` (and parents) if it doesn't exist, then writes
    /// `dir/{profile}.xml` for each entry in `profiles`, e.g. `["EQ", "SSH"]` ->
    /// `dir/EQ.xml`, `dir/SSH.xml`.
    fn write_xml_files(&self, dir: PathBuf, profiles: Vec<String>) -> PyResult<()> {
        let ds = self.lock()?;
        let named = |path: &Path, e| map_err(format!("{}: {e}", path.display()));
        std::fs::create_dir_all(&dir).map_err(|e: std::io::Error| named(&dir, e))?;
        for profile in &profiles {
            let xml =
                cimmodel::convert::dataset_to_xml_for_profile(&ds, profile).map_err(map_err)?;
            let path = dir.join(format!("{profile}.xml"));
            std::fs::write(&path, &xml).map_err(|e| named(&path, e))?;
        }
        Ok(())
    }
}

/// Lexical value of a term: IRIs and literal values as plain strings, so Python callers get
/// `"urn:uuid:..."` and `"2.2"` rather than N-Triples decoration.
#[cfg(feature = "sparql")]
fn term_to_string(term: &cimsparql::Term) -> String {
    match term {
        cimsparql::Term::NamedNode(n) => n.as_str().to_string(),
        cimsparql::Term::BlankNode(b) => format!("_:{}", b.as_str()),
        cimsparql::Term::Literal(l) => l.value().to_string(),
    }
}

#[cfg(feature = "sparql")]
fn node_to_string(node: &cimsparql::NamedOrBlankNode) -> String {
    match node {
        cimsparql::NamedOrBlankNode::NamedNode(n) => n.as_str().to_string(),
        cimsparql::NamedOrBlankNode::BlankNode(b) => format!("_:{}", b.as_str()),
    }
}

fn violations_to_py(violations: Vec<cimvalidation::Violation>) -> Vec<PyViolation> {
    violations
        .into_iter()
        .map(|v| PyViolation {
            object_id: v.object_id,
            rule_id: v.rule_id,
            name: v.name,
            class: v.class,
            property: v.property,
            message: v.message,
            severity: v.severity,
            description: v.description,
        })
        .collect()
}

/// A single SHACL or custom validation finding.
#[pyclass(frozen)]
pub struct PyViolation {
    pub object_id: String,
    pub rule_id: String,
    pub name: String,
    pub class: String,
    pub property: String,
    pub message: String,
    pub severity: String,
    pub description: String,
}

#[pymethods]
impl PyViolation {
    #[getter]
    fn object_id(&self) -> &str {
        &self.object_id
    }
    #[getter]
    fn rule_id(&self) -> &str {
        &self.rule_id
    }
    #[getter]
    fn name(&self) -> &str {
        &self.name
    }
    /// The CIM class of the offending element. Named ``class_`` to avoid the Python keyword.
    #[getter]
    fn class_(&self) -> &str {
        &self.class
    }
    #[getter]
    fn property(&self) -> &str {
        &self.property
    }
    #[getter]
    fn message(&self) -> &str {
        &self.message
    }
    #[getter]
    fn severity(&self) -> &str {
        &self.severity
    }
    #[getter]
    fn description(&self) -> &str {
        &self.description
    }

    fn __repr__(&self) -> String {
        format!(
            "[{}] {} — {} ({})",
            self.severity, self.rule_id, self.message, self.object_id
        )
    }
}

/// The files of a model, read and kept apart, as validation needs them: the files' own
/// datasets, where a `PyCimDataset` of several files is their merge. Cannot be changed.
#[pyclass(frozen)]
pub struct PyModelSet {
    files: Vec<CimDataset>,
}

#[pymethods]
impl PyModelSet {
    /// Read the files in parallel, without the GIL.
    #[new]
    fn new(py: Python<'_>, paths: Vec<PathBuf>) -> PyResult<Self> {
        let paths: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();
        let files = py
            .allow_threads(|| {
                CimDataset::decode_files_parallel_separate(&paths).map_err(|e| e.to_string())
            })
            .map_err(map_err)?;
        Ok(Self { files })
    }

    /// The number of files.
    fn __len__(&self) -> usize {
        self.files.len()
    }

    /// The files merged into one dataset, a copy.
    fn dataset(&self, py: Python<'_>) -> PyCimDataset {
        let merged = py.allow_threads(|| {
            let mut merged = CimDataset::new();
            for ds in &self.files {
                merged.merge(ds.clone());
            }
            merged
        });
        PyCimDataset {
            inner: std::sync::Mutex::new(Inner::new(merged)),
        }
    }

    /// What `validate_files` finds in the files, without the GIL.
    #[pyo3(signature = (profiles=None, solved=None, common=false, quality=false, silence=None, strict=false))]
    #[allow(clippy::too_many_arguments)]
    fn validate(
        &self,
        py: Python<'_>,
        profiles: Option<Vec<String>>,
        solved: Option<bool>,
        common: bool,
        quality: bool,
        silence: Option<Vec<String>>,
        strict: bool,
    ) -> Vec<PyViolation> {
        violations_to_py(py.allow_threads(|| {
            let silence = silence.unwrap_or_default();
            let files = &self.files;
            let mut cfg =
                cimvalidation::combined_config(files, profiles, solved, common, quality, silence);
            cfg.strict = strict;
            cimvalidation::validate_set(files, &cfg)
        }))
    }
}

/// Validate a set of CGMES profile files using two-phase validation.
///
/// Phase 1 runs per-profile (local) SHACL and SPARQL rules against each file's
/// individual dataset before merging. Phase 2 runs cross-profile rules on the
/// merged dataset. This is the recommended entry point for validation.
///
/// Parameters
/// ----------
/// paths:
///     Paths to the CGMES RDF/XML files to validate.
/// profiles:
///     Profile short names to check, e.g. ``["EQ", "SSH"]``.
///     ``None`` (default) uses auto-detected profiles.
///     A file that declares no known profile is checked for all of these, or,
///     with ``None``, for none, which a warning says
///     (``cimoxide:File.noHeader``, ``cimoxide:File.unknownProfile``).
/// solved:
///     ``True`` forces solved-case checks; ``False`` forces not-solved checks;
///     ``None`` (default) auto-detects from the dataset.
/// common:
///     Enable cross-profile common checks (default ``False``).
/// quality:
///     Enable CIMdesk modeling quality checks (default ``False``).
/// silence:
///     Rule IDs to suppress, e.g. ``["Rule-EQ-1", "Rule-EQ-2"]``.
/// strict:
///     Report what ENTSO-E's rules give as written, known mistakes included
///     (default ``False``). Rules loaded from files always run so.
#[pyfunction]
#[pyo3(signature = (paths, profiles=None, solved=None, common=false, quality=false, silence=None, strict=false))]
#[allow(clippy::too_many_arguments)]
fn validate_files(
    paths: Vec<PathBuf>,
    profiles: Option<Vec<String>>,
    solved: Option<bool>,
    common: bool,
    quality: bool,
    silence: Option<Vec<String>>,
    strict: bool,
) -> PyResult<Vec<PyViolation>> {
    // Decode each file into its own dataset, in parallel.
    let path_refs: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();
    let per_file: Vec<CimDataset> =
        CimDataset::decode_files_parallel_separate(&path_refs).map_err(map_err)?;

    let mut cfg = cimvalidation::combined_config(
        &per_file,
        profiles,
        solved,
        common,
        quality,
        silence.unwrap_or_default(),
    );
    cfg.strict = strict;
    Ok(violations_to_py(cimvalidation::validate_files(
        per_file, &cfg,
    )))
}

#[pymodule]
fn cimoxide(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyCimDataset>()?;
    m.add_class::<PyCimDatasetIter>()?;
    m.add_class::<PyViolation>()?;
    m.add_class::<PyModelSet>()?;
    m.add_function(wrap_pyfunction!(validate_files, m)?)?;
    Ok(())
}
