# Data: loading schemas, SPARQL, RDF/XML export

## Loading schemas and shapes at runtime

Class and shape tables are compiled in, but `cimox`, the servers and the Python bindings can load
either from the ENTSO-E files instead, so a new profile version is a data load, not a recompile.
The files' SPARQL rules come with the shapes ([validation](validation.md#the-profiles-own-queries)):

```bash
CIMOXIDE_PROFILES=CGMES-AP:NC-AP cimox validate model.xml
```

Resolution is explicit `load_from` > `CIMOXIDE_PROFILES` > generated table. The variable lists
directories, separated as in `PATH`, searched five levels deep for RDFS, SHACL and PROF files.
Each file is sorted by what its header declares (its `owl:versionIRI` and the `cim:` namespace
it binds), not by where it sits or its name, so any layout works, ENTSO-E's former
`application-profiles-library` included. The first file found for a profile wins; another
version of it later is reported. A family whose files the directories don't hold keeps its
generated tables, and one whose files fail to parse warns and falls back. In library crates
this sits behind the `dynamic-schema` / `dynamic-shapes` features, off by default.

### CGMES 2.4.15

2.4.15 has tables of its own beside those of 3.0, built in. The namespace of a file's objects tells
which a model is read with, so one process can hold models of both. Classes, attributes, rules and the
`cim:` of queries are then those of the model's version, here
`http://iec.ch/TC57/2013/CIM-schema-cim16#`.

- **One version for each model.** In a set with files of both, each file is checked by its own version's rules,
  and `cimoxide:Files.mixedVersions` is reported. [Convert](howto/convert.md) those of 2.4.15.
- **JSON** does not say the version: a model written as JSON is read back as 3.0.
- **In library crates** the tables are behind the feature `cgmes-2-4` of `cimoxide-model` and
  `cimoxide-validation`, off by default; the `cimoxide` crate, the programs and the Python package have
  them. A build without them reads 2.4.15 as 3.0, which leaves out most rules.
- **Loading its files** works as for the others: branch `cgmes-v2-4` of ENTSO-E's
  `application-profiles-library`, here the submodule `CGMES-AP-2.4.15`. They have neither `owl:versionIRI` nor
  PROF descriptors; what each is for is read from its `@base`, its fixed values and its classes
  (`cimschema::cgmes24`).

| Cost (`scripts/bench_schema_source.sh`, `bench_shape_source.sh`) | From RDFS | From SHACL |
|---|---|---|
| Startup, per process | +25 ms | +163 ms |
| Throughput | decode +3.5% | validate unchanged (±2%) |
| Peak RSS | +6.2 MB | +51 MB |

Cross-run drift in these benches has been measured at 20% for identical code, so a difference
under ~5% needs a second independent A/B before it means anything.

## SPARQL

`cimsparql` materialises a `CimDataset` into an in-memory RDF graph and runs SPARQL 1.1 over
it — SELECT, ASK, CONSTRUCT and DESCRIBE, including joins across profiles.

```rust
use cimsparql::{CimStore, QueryResults};

let ds = cimmodel::CimDataset::decode_files(&paths)?;
let store = CimStore::from_dataset(&ds)?;
if let QueryResults::Solutions(solutions) = store.query(
    "SELECT ?name ?r WHERE { ?s a cim:ACLineSegment ;
                                cim:IdentifiedObject.name ?name ;
                                cim:ACLineSegment.r ?r }",
)? {
    for solution in solutions { println!("{:?}", solution?); }
}
```

```python
rows = dataset.query("SELECT ?s WHERE { ?s a cim:ACLineSegment }")
```

`cim:`, `eu:`, `md:`, `dm:`, `rdf:` and `xsd:` are pre-bound, so a `sh:select` body from the
SHACL files can be pasted in unchanged; a query's own prefixes win, and `query_raw` binds
nothing. oxigraph is built with `default-features = false` — pure Rust, no RocksDB. `cimox`
and `cimoxide-py` include SPARQL behind the default `sparql` feature.

How data becomes RDF: the CGMES schema table restores what the decoder strips — each class's
and attribute's namespace (so `eu:` attributes stay out of `cim:`), a literal's XSD type
(`Float` → `xsd:double`) and an enumeration's value namespace. Subjects normalise onto
`urn:uuid:` (non-UUIDs onto `http://cimoxide/id#`). Every field becomes a quad, including
undeclared ones. Everything goes in the default graph; elements record no source file.

**Cost.** The graph is held in addition to the elements. Merged RealGrid (117 MB RDF/XML,
188,551 elements → 1.3 M quads): building the store takes 2.7 s, `cimox query` peaks at
900 MB against 350 MB for `import`; a two-hop join takes 80 ms. `GraphOptions::with_types`
restricts materialisation to the classes a query touches.

## RDF/XML export

`cimmodel::convert` writes CGMES RDF/XML as a flat dump (`dataset_to_xml`) or per profile
(`dataset_to_xml_for_profile`, `cimox convert --to xml --profile EQ,SSH`).

Prefixes come from the schema and are decided **per field**, since CGMES mixes them on one
element (`eu:BoundaryPoint` with `eu:BoundaryPoint.toEndName` and
`cim:IdentifiedObject.description`). Enum values are written as absolute IRIs, mRID
references as local fragments. Re-encoding `FullGrid_EQ.xml` reproduces its prefix
distribution exactly.

Profile routing is purely from the schema: an element goes to profile P iff its class's
`origins` list P, as a definition (`rdf:ID`) if P is the class's dominant origin, otherwise as
a reference (`rdf:about`) with only P's fields. EQBD dominates nothing (EQ outranks it), so it
is treated as self-defining: `rdf:ID` plus every member field, matching `FullGrid_EQBD.xml`.
A header read from a file is reused, and the export then has the content of every profile it
declares: an EQ file that declares ShortCircuit too keeps that data, and exporting its `SC`
gives the same document, so ask for one of them only.
Known limitation: exporting a *merged* dataset to EQBD emits every boundary-class instance,
since the EQ/EQBD split is per instance. Round-tripping a single EQBD file is exact.
