//! Several datasets in one store, each in its own named graph; NC's data in NC's namespaces.

use std::path::Path;

use cimmodel::CimDataset;
use cimsparql::{CimSparqlError, CimStore, Part, QueryResults};

fn decode(name: &str) -> CimDataset {
    CimDataset::decode_file(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata")
            .join(name),
    )
    .unwrap()
}

fn count(store: &CimStore, sparql: &str, graphs: &[&str]) -> usize {
    match store.query_in(sparql, graphs).unwrap() {
        QueryResults::Solutions(s) => s.count(),
        _ => panic!("not a SELECT"),
    }
}

const EQ: &str = "urn:test:eq";
const CO: &str = "urn:test:co";

/// A store of datasets, each with the graph it gets for itself, and with their merge or not.
fn store(parts: &[(Option<&str>, &CimDataset)], merge: bool) -> Result<CimStore, CimSparqlError> {
    let parts: Vec<Part> = (parts.iter())
        .map(|&(graph, dataset)| Part {
            dataset,
            graph,
            merge,
        })
        .collect();
    CimStore::from_parts(&parts)
}

#[test]
fn a_query_reads_the_graphs_it_is_given() {
    let (eq, co) = (
        decode("test_sparql_EQ_001.xml"),
        decode("test_nc_CO_001.xml"),
    );
    let store = store(&[(Some(EQ), &eq), (Some(CO), &co)], true).unwrap();
    let all = "SELECT ?s WHERE { ?s a ?type }";
    let (in_eq, in_co, both) = (
        count(&store, all, &[EQ]),
        count(&store, all, &[CO]),
        count(&store, all, &[]),
    );
    assert_eq!(in_eq, eq.entries.len());
    assert_eq!(in_co, co.entries.len());
    assert_eq!(both, in_eq + in_co);
}

/// NC binds `cim:` to `https://cim.ucaiug.io/ns#` and keeps its own classes in `nc:`; a
/// query written for NC data finds it only if the store writes it there.
#[test]
fn nc_data_lands_in_nc_namespaces() {
    let co = decode("test_nc_CO_001.xml");
    let store = store(&[(None, &co)], true).unwrap();
    let contingencies = "PREFIX nc: <https://cim4.eu/ns/nc#>
        PREFIX cim: <https://cim.ucaiug.io/ns#>
        SELECT ?c WHERE { ?c a nc:OrdinaryContingency ; cim:IdentifiedObject.name ?n }";
    assert_eq!(count(&store, contingencies, &[]), 1);
    let cgmes = "PREFIX cim: <http://iec.ch/TC57/CIM100#>
        SELECT ?c WHERE { ?c cim:IdentifiedObject.name ?n }";
    assert_eq!(count(&store, cgmes, &[]), 0);
}

/// A triple two files both state is one triple of the merge, as a query counting it
/// expects; read as a union of the files' graphs it would match twice.
#[test]
fn the_merge_holds_a_triple_once() {
    let eq = decode("test_sparql_EQ_001.xml");
    let store = store(&[(Some(EQ), &eq), (Some("urn:test:again"), &eq)], true).unwrap();
    let all = "SELECT ?s WHERE { ?s a ?type }";
    assert_eq!(count(&store, all, &[]), eq.entries.len());
    assert_eq!(count(&store, all, &[EQ]), eq.entries.len());
}

#[test]
fn without_the_merge_only_named_graphs_are_filled() {
    let eq = decode("test_sparql_EQ_001.xml");
    let co = decode("test_nc_CO_001.xml");
    let all = store(&[(Some(EQ), &eq), (None, &co)], true).unwrap();
    let apart = store(&[(Some(EQ), &eq), (None, &co)], false).unwrap();
    let query = "SELECT ?s WHERE { ?s ?p ?o }";
    let in_eq = count(&all, query, &[EQ]);
    assert!(in_eq > 0);
    assert_eq!(count(&apart, query, &[EQ]), in_eq);
    assert_eq!(count(&apart, query, &[]), 0);
    assert_eq!(apart.stats().quads, in_eq);
}
