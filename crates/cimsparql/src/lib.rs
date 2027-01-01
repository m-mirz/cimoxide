//! SPARQL 1.1 querying over a decoded CGMES dataset.
//!
//! [`CimStore`] materialises a [`cimmodel::CimDataset`] into an in-memory RDF store and
//! runs SPARQL against it:
//!
//! ```no_run
//! use cimmodel::CimDataset;
//! use cimsparql::{CimStore, QueryResults};
//!
//! let ds = CimDataset::decode_file(std::path::Path::new("MicroGrid_EQ.xml"))?;
//! let store = CimStore::from_dataset(&ds)?;
//! if let QueryResults::Solutions(solutions) = store.query(
//!     "SELECT ?s ?name WHERE { ?s a cim:ACLineSegment ; cim:IdentifiedObject.name ?name }",
//! )? {
//!     for s in solutions {
//!         println!("{:?}", s?);
//!     }
//! }
//! # Ok::<_, Box<dyn std::error::Error>>(())
//! ```
//!
//! Queries are run against the default graph. Per-profile named graphs are not possible:
//! an `Element` records no source-file provenance.

pub mod format;
pub mod iri;
pub mod triples;

use cimmodel::CimDataset;
use oxigraph::sparql::SparqlEvaluator;
use oxigraph::store::Store;

pub use oxigraph::model::{
    GraphName, Literal, NamedNode, NamedOrBlankNode, Quad, Term, Triple, Variable,
};
pub use oxigraph::sparql::{QueryResults, QuerySolution};
pub use triples::{GraphOptions, Stats, quads, quads_in};

/// Anything that can go wrong building or querying the store.
#[derive(Debug)]
pub enum CimSparqlError {
    /// The in-memory store rejected a load or a read.
    Storage(oxigraph::store::StorageError),
    /// The query failed to parse.
    Parse(oxigraph::sparql::SparqlSyntaxError),
    /// The query parsed but failed while evaluating.
    Evaluation(oxigraph::sparql::QueryEvaluationError),
    /// Serialising results failed.
    Format(std::io::Error),
    /// A namespace from the generated tables is not a valid IRI.
    Iri(oxigraph::model::IriParseError),
}

impl std::fmt::Display for CimSparqlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Storage(e) => write!(f, "store error: {e}"),
            Self::Parse(e) => write!(f, "invalid SPARQL: {e}"),
            Self::Evaluation(e) => write!(f, "query evaluation failed: {e}"),
            Self::Format(e) => write!(f, "could not write results: {e}"),
            Self::Iri(e) => write!(f, "invalid namespace IRI: {e}"),
        }
    }
}

impl std::error::Error for CimSparqlError {}

impl From<oxigraph::store::StorageError> for CimSparqlError {
    fn from(e: oxigraph::store::StorageError) -> Self {
        Self::Storage(e)
    }
}
impl From<oxigraph::sparql::SparqlSyntaxError> for CimSparqlError {
    fn from(e: oxigraph::sparql::SparqlSyntaxError) -> Self {
        Self::Parse(e)
    }
}
impl From<oxigraph::sparql::QueryEvaluationError> for CimSparqlError {
    fn from(e: oxigraph::sparql::QueryEvaluationError) -> Self {
        Self::Evaluation(e)
    }
}
impl From<oxigraph::model::IriParseError> for CimSparqlError {
    fn from(e: oxigraph::model::IriParseError) -> Self {
        Self::Iri(e)
    }
}
impl From<std::io::Error> for CimSparqlError {
    fn from(e: std::io::Error) -> Self {
        Self::Format(e)
    }
}

/// An in-memory RDF view of a [`CimDataset`], queryable with SPARQL.
pub struct CimStore {
    store: Store,
    stats: Stats,
    /// What [`CimStore::query`] binds: the prefixes of the version of CGMES it holds.
    prefixes: &'static [(&'static str, &'static str)],
}

/// One dataset of a store made of several ([`CimStore::from_parts`]).
pub struct Part<'a> {
    pub dataset: &'a CimDataset,
    /// The named graph it gets for itself, if any.
    pub graph: Option<&'a str>,
    /// Whether it goes into the default graph, the merge.
    pub merge: bool,
}

impl CimStore {
    /// Materialise the whole dataset.
    pub fn from_dataset(ds: &CimDataset) -> Result<Self, CimSparqlError> {
        Self::from_dataset_with(ds, &GraphOptions::new())
    }

    /// Materialise the dataset under [`GraphOptions`].
    pub fn from_dataset_with(ds: &CimDataset, opts: &GraphOptions) -> Result<Self, CimSparqlError> {
        let store = Store::new()?;
        let mut stats = Stats::default();
        let mut loader = store.bulk_loader();
        loader.load_quads(quads(ds, opts, &mut stats))?;
        // The bulk loader buffers; without commit() it drops everything silently.
        loader.commit()?;
        let prefixes = &iri::Names::of(ds.registry()).prefixes;
        Ok(Self {
            store,
            stats,
            prefixes,
        })
    }

    /// Materialise several datasets into the default graph, their merge, and each one given
    /// a name into a named graph of its own too, so a query can run on one of them
    /// ([`query_in`](Self::query_in)). A graph of its own costs a second copy of the
    /// dataset's quads, so only a dataset some query reads alone needs one.
    ///
    /// The merge is loaded rather than read as the union of the named graphs: a triple two
    /// files both state (an object's `rdf:type`, written again by every profile that adds to
    /// it) is one triple of the merge, as the profiles' queries count it, but a match in
    /// each graph of a union. FullGrid's SC file restating its transformer ends made every
    /// end count twice.
    ///
    /// Where no part is in the merge, the default graph stays empty: for when every query
    /// names the graphs it reads.
    pub fn from_parts(parts: &[Part]) -> Result<Self, CimSparqlError> {
        let store = Store::new()?;
        let mut stats = Stats::default();
        let opts = GraphOptions::new();
        let mut loader = store.bulk_loader();
        for part in parts {
            if part.merge {
                let graph = GraphName::DefaultGraph;
                loader.load_quads(quads_in(part.dataset, &opts, &mut stats, graph))?;
            }
            if let Some(name) = part.graph {
                let graph = GraphName::NamedNode(NamedNode::new(name)?);
                let mut again = Stats::default();
                let counted = if part.merge { &mut again } else { &mut stats };
                loader.load_quads(quads_in(part.dataset, &opts, counted, graph))?;
            }
        }
        loader.commit()?;
        let version = parts.iter().find_map(|p| p.dataset.version);
        let reg = version.and_then(cimmodel::registry::registry);
        let reg = reg.unwrap_or_else(cimmodel::registry::type_registry);
        Ok(Self {
            store,
            stats,
            prefixes: &iri::Names::of(reg).prefixes,
        })
    }

    /// Run a query with no prefixes pre-bound, on the named graphs `graphs` as its
    /// default graph, or on the merge of all of them when `graphs` is empty.
    pub fn query_in(
        &self,
        sparql: &str,
        graphs: &[&str],
    ) -> Result<QueryResults<'static>, CimSparqlError> {
        let mut query = SparqlEvaluator::new().parse_query(sparql)?;
        if !graphs.is_empty() {
            let names = graphs
                .iter()
                .map(|g| NamedNode::new(*g).map(GraphName::NamedNode))
                .collect::<Result<Vec<_>, _>>()?;
            query.dataset_mut().set_default_graph(names);
        }
        Ok(query.on_store(&self.store).execute()?)
    }

    /// Run a query with the CGMES namespaces pre-bound, so `cim:`, `eu:`, `md:`, `dm:`,
    /// `rdf:` and `xsd:` resolve without a prologue, `cim:` to that of the data's version. This is what lets an ENTSO-E
    /// `sh:select` body be pasted in unchanged. A query declaring a prefix itself wins.
    pub fn query(&self, sparql: &str) -> Result<QueryResults<'static>, CimSparqlError> {
        self.evaluate(sparql, true)
    }

    /// Run a query with no prefixes pre-bound.
    pub fn query_raw(&self, sparql: &str) -> Result<QueryResults<'static>, CimSparqlError> {
        self.evaluate(sparql, false)
    }

    fn evaluate(
        &self,
        sparql: &str,
        bind_prefixes: bool,
    ) -> Result<QueryResults<'static>, CimSparqlError> {
        let mut evaluator = SparqlEvaluator::new();
        if bind_prefixes {
            for (prefix, ns) in self.prefixes {
                evaluator = evaluator.with_prefix(*prefix, *ns)?;
            }
        }
        Ok(evaluator
            .parse_query(sparql)?
            .on_store(&self.store)
            .execute()?)
    }

    /// Number of quads in the store.
    pub fn len(&self) -> Result<usize, CimSparqlError> {
        Ok(self.store.len()?)
    }

    pub fn is_empty(&self) -> Result<bool, CimSparqlError> {
        Ok(self.store.is_empty()?)
    }

    /// What materialisation saw — unmapped predicates and totals.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// The underlying store, for SPARQL UPDATE, dumping, or anything else oxigraph offers.
    pub fn store(&self) -> &Store {
        &self.store
    }
}

/// The namespace bindings [`CimStore::query`] pre-binds for CGMES 3.0: each of its
/// namespaces, plus `xsd:`.
pub fn prefixes() -> &'static [(&'static str, &'static str)] {
    iri::sparql_prefixes()
}
