# AGENTS.md

Guidance for AI coding agents (Claude Code, Codex, Cursor and others) working in this repository.

## What This Project Does

cimoxide is a Rust workspace for ENTSO-E CGMES and NC (Network Codes) data. It reads the
IEC 61970/61968 RDFS and SHACL schemas, generates class tables that RDF/XML decodes against
and shape tables that one interpreter validates against, and converts and queries the data.

## Common Commands

```bash
git submodule update --init --recursive   # tests and codegen need the submodules
cargo build
cargo test                                # all crates
cargo test -p cimoxide-gen --test codegen cimmodel_codegen_stable   # one test
cargo bench -p cimoxide-model
cargo run -p cimoxide-gen                 # regenerate cimmodel and cimvalidation
cargo fmt --all && cargo fmt --manifest-path cimoxide-py/Cargo.toml   # CI checks both
```

Formatting is rustfmt's defaults, no `rustfmt.toml`; the generated modules are declared
`#[rustfmt::skip]`.

Submodules: `CGMES-AP/` and `NC-AP/` (ENTSO-E RDFS and SHACL, which ENTSO-E split out of
`application-profiles-library`),
`CGMES-Test-Configurations/` (real test datasets) and `benchmark-grids/` (MATPOWER and other
cases, for `cimimport`'s tests; the same repo and commit gridoxide pins). `relicapgrid/` (ENTSO-E's ReliCapGrid,
for `scripts/relicapgrid`'s harness) is `update = none`: fetch it with
`git submodule update --init --checkout relicapgrid`.

## Crates

Data flow: RDFS/SHACL → `cimgen` → `cimmodel` (class tables) + `cimvalidation` (shape tables).

| Directory / `use` | crates.io package | Role |
|---|---|---|
| `cimgen/` | `cimoxide-gen` (binary `cimgen`) | code generator |
| `cimschema/` | `cimoxide-schema` | RDFS and SHACL parser, shared by `cimgen` and the runtime loaders |
| `cimmodel/` | `cimoxide-model` | class tables, decoder, RDF/XML and JSON conversion |
| `cimvalidation/` | `cimoxide-validation` | shape-table interpreter plus hand-written `sh:sparql` rules |
| `cimsparql/` | `cimoxide-sparql` | SPARQL 1.1 over an in-memory oxigraph store |
| `cimoxide/` | `cimoxide` | facade re-exporting the above |
| `cimoxide-cli/` | `cimoxide-cli` (binary `cimox`) | CLI |
| `cimview/` | `cimoxide-view` | a model set's grid and tree, with findings, as JSON for whatever draws them; its files' index and text edits across them |
| `cimimport/` | `cimoxide-import` | other grid formats into CGMES 3.0, a file's contents in and the model's files out (`convert`) or its objects (`read`, the same model without serialising it): MATPOWER `.m`, UCTE-DEF `.uct`, PSS/E `.raw` (with the `.seq` and `.dyr` that add to it, `read_with`), PowerFactory `.dgs`, PowSyBl IIDM `.xiidm` and `.jiidm` (versions 1.0 to 1.19, which `iidm::parse` brings to one set of names; ids that are UUIDs stay as mRIDs) and pandapower `.json` (format 3.0 and later; told by its contents, `Format::told`, as the extension says nothing), each a module whose `parse` reads and whose `map` builds, with `grid`, `dc`, `windings` and `build` shared, and CGMES 2.4.15 sets (`cgmes24`, on decoded datasets, only what the versions differ in); what the source has and CGMES can't hold comes back as data, `Converted::source` (`source.rs`), which the CLI and the servers write to `<stem>.source.json` beside the model, by the source's own names, noted and kept in one call (`leave_out`, `Report::lose`, `Map::lose`); tests read the `benchmark-grids/` submodule |
| `cimoxide-lsp/` | `cimoxide-lsp` (binary `cimlsp`) | language server; VS Code extension in `editors/vscode/` |
| `cimoxide-mcp/` | `cimoxide-mcp` (binary `cimmcp`) | MCP server for chat clients; bundled and registered by the extension |
| `cimoxide-py/` | — | PyO3 bindings, outside the workspace |

`cargo -p` takes the package name. Each crate sets an explicit `[lib] name`.

### Generated files — do not hand-edit

- `cimmodel/src/generated/` (`cgmes_classes.rs`, `nc_classes.rs`, `mod.rs`). `.gitignore` and
  `make clean` cover that directory alone; new hand-written modules go directly in `src/`.
- `cimvalidation/src/{cgmes_shapes,cgmes_profiles,nc_shapes,nc_profiles}.rs`.

Everything else (`base.rs`, `registry.rs`, `decode.rs`, `convert.rs`, `schema_source.rs`,
`bag.rs`, `shapes.rs`, `sparql/`, `detect.rs`, …) is hand-written.

### `cimmodel`

**There are no generated types.** Every element of every family is an `Element`: its class
(`&'static ClassDef`), its mRID, its fields as written (`Class.attr` → `FieldValue`, values
unparsed) and which fields were repeated. Undeclared attributes and unparseable values are
kept, not dropped.

Each family's generated file holds one `SCHEMA: Schema` — classes (`ClassDef`/`AttrDef`),
profiles (code → URI) and namespace bindings. That is everything the crates know about a
family: the decoder, validation, export and SPARQL all read it through
`registry::type_registry()` (`schema(family)`, `attr_of`, `family_attr`). `AttrDef` carries
`used` (an association end some profile exchanges), `xsd` and `value_ns`; classes and
attributes carry the vocabulary's `rdfs:comment` as `comment`, and `Schema::enums` lists each
enumeration with its values and theirs (`Schema::enum_value("WindingConnection.D")`) (first non-empty profile in
file-name order wins; `cimlsp` hover and `cimmcp describe_class` show it); both
`classes_gen.rs` and the runtime loader derive them through `cimschema::table`.

- `base.rs` — `Element`, `FieldValue`, `FastMap`/`FieldMap`, `ClassDef`/`AttrDef`,
  `TypeRegistry` (`(namespace, local name)` → class, bare-name fallback for CGMES, inherited
  attributes via `attr(class, id)`, `chain(class)`)
- `decode.rs` — streaming parser → `CimDataset { entries, by_type }`; `decode_file`,
  `decode_files`, `decode_str`. `merge`: a later scalar wins, reference lists join, duplicate
  tracking stays per file. An object typed differently by different files keeps every type
  (`Element::types`); its class and `by_type` bucket are the most specific one.
  `CimDataset::type_conflicts` lists objects whose types are unrelated (neither an ancestor of the
  other). A difference header's statement blocks (`rdf:parseType="Statements"` on a CGMES
  `dm:DifferenceModel`'s `forwardDifferences`/`reverseDifferences`/`preconditions` or an NC
  `dcatcim:DifferenceSet`'s `forwardDifference`/`reverseDifference`) are read by the same loop
  one level down (`parse_events` recursing), each into a dataset of its own in
  `CimDataset::differences`; never into `entries`.
- `difference.rs` — `Differences` (a header's blocks: typed statements as objects of their class,
  an `rdf:Description` among the block's `foreign` with `Class.attr` keys). `CimDataset::apply`
  applies one statement by statement (IEC 61970-552: preconditions checked, reverse removed,
  forward added; an object left with no type and no values removed, one given a type created)
  and returns `Applied` (added, removed as they were, changed fields before and after, statements
  that did not hold, reported rather than fatal). `Differences::between(before, after)` is its
  inverse: applied to `before` it gives `after`. The encoder writes a header's blocks back inside
  it, in the order read.
- `convert.rs` — RDF/XML export (`dataset_to_xml`, `dataset_to_xml_for_profile`) and JSON
  (`{mrid: {"_type", "id", "Class.attr": "value" | [...], "_lang"?: {key: [tags]}}}`).
  JSON cannot say whether a string is a reference; `CimDataset::element_from_json` (used by
  cimoxide-py's `__setitem__`) holds a field as the dataset holds it on objects of the same
  class, else as the class table declares it. `convert_nc.rs` — one NC
  profile's export (DCAT header, elements, fields), which `dataset_to_xml_for_profile`
  dispatches to for an NC code, and the NC and foreign part of `dataset_to_xml`, which
  writes the whole dataset as read. An unknown profile code is an error.
- An object of a class no table knows (reference data's SKOS/PROV/DCAT) goes to
  `CimDataset::foreign`, keyed by its full IRI (`_:label` for an `rdf:nodeID`), with a
  `base::foreign_class` whose `qualified` name is the class IRI. Apart from `entries`, so
  validation, SPARQL and CIM lookups never see one (`CimDataset::unknown_classes` counts them,
  for a program to say so); only the encoder and `foreign()` in
  cimoxide-py do.
- What the decoded value loses of how it was written is kept per dataset for the encoder:
  `field_forms` by (class, key) — a field's namespace where not its declaration's (the DCAT
  header's `dcterms:`/`prov:` properties), its `rdf:datatype`, the namespace a non-local
  reference was cut from; `type_ns` — an element's namespace where not its class's;
  `prefixes` — the documents' prefix bindings. JSON carries none of them.
- `schema_source.rs` — generated vs. RDFS-loaded class tables
- `phases.rs` — standard CIM classes for unbalanced grids that no CGMES profile has
  (`EnergyConsumerPhase`, `PerLengthPhaseImpedance`, …), written in Rust and added by the
  registry to either CGMES table. Their profile code is `PH`, in a file of its own that adds to
  EQ and SSH; units are CGMES's. Rules in `cimvalidation/src/sparql/phases.rs`. A class goes
  here only if an importer fills it and a program reads it.

Performance invariants:
- Field keys are `&'static str`: declared attributes use the class table's key, others go
  through `base::intern` (leaks each distinct name once). Don't reintroduce `String` keys.
- `FastMap` uses a hand-written Fx-style hasher with a fixed seed, so `by_type` order and
  violation order are reproducible. Core crates take no dependency for it; never pull in
  crates that are only in `Cargo.lock` via oxigraph.

### `cimvalidation`

Entry points: `validate_files(per_file, cfg)` (per-file checks in parallel, then
cross-profile on the merged dataset), `validate_header`, `validate_profile_local`,
`validate_crossprofile`, `validate_profile_shacl` / `validate_crossprofile_shacl` (table
only, no SPARQL rules), `validate_nc_profile` / `validate_nc_merged`, `combined_config`.
CGMES profiles: `EQ OP DY SV SSH SC GL DL EQBD`; `PH` is ours (`cimmodel/src/phases.rs`).

Hand-written SPARQL rules (`src/sparql/`) read attributes through `sparql::Fields`
(`f64("Class.attr")`, `reference`, `enumeration`, …): last value of a repeated scalar,
`true` only for the text `true`, a single-valued reference written twice is absent, and the
key is the declaring class (`Equipment.inService` on a Breaker). Rules for writing them,
audited against the `<rule>.rq` files in `validate/shacl-sparql/` of
`entsoe/application-profiles-library` at `d8b2d21` (no longer published since its split):
- **An absent value is not a value.** Never default a missing number to 0; a pattern-bound
  value must be present, an `OPTIONAL` one compared only when given. `bound(?x)` is
  `Fields::has`; a flag is `== Some(true)`.
- Where the SPARQL cannot report (misspelt property, contradictory bindings, …), implement
  its `sh:description` and say so at the rule.
- Don't hand-write a rule the shape table already runs (`sh:and`/`sh:xone` node shapes).
- `cimvalidation::sparql_shapes` (feature `sparql-shapes`) runs the queries as written;
  `tests/sparql_shapes.rs` compares it with the hand-written rules and lists every
  difference with its reason (`KNOWN`). A change to a rule that moves a difference updates
  that table.
- `Fields::of_class`/`get` match the exact class; a lookup through a reference uses
  `Fields::of`.
- The Complex `*SolvedMAS`/`*NotSolvedMAS` rules (`sparql::mas_groups`) and the `!NS`
  table shapes run on the merged dataset, so dataset-wide counts span every file given.
- A rule in one profile's file that reads another profile's attributes (check the
  attribute's `origins`) runs on the merged dataset too, from `sparql::across_groups`:
  per file it never fires (CsConverter ranges: SSH mode vs. EQ limits) or misfires.
- `cimvalidation/tests/sparql_presence.rs` tests each rule with values present, absent and zero.

### `cimsparql`

`CimStore::from_dataset(&ds)` / `from_dataset_with(&ds, &GraphOptions)` / `.query(..)`;
`quads(..)` streams without a store. oxigraph is used with `default-features = false` (no
RocksDB / C++). Needs the CGMES schema table for IRIs, XSD types and enum namespaces.
`cimox` and `cimoxide-py` depend on it behind a default-on `sparql` feature.

## Profile Families

CGMES (`CGMES/RDFS`, 446 classes) and NC (`NCP/RDFS`, 596 classes); `Family` in
`cimgen/src/schema/family.rs` holds what differs. They share 164 class names and both use
the prefix `cim`, so **only the namespace tells them apart** (`http://iec.ch/TC57/CIM100#`
vs `https://cim.ucaiug.io/ns#`). The decoder resolves `(namespace, local name)` with a
bare-name fallback.

- NC `type_name`s and `by_type` keys carry an `nc:` prefix.
- NC exports per profile (`dataset_to_xml_for_profile`) or as part of the whole dataset
  (`dataset_to_xml`). Ids are written in the form read (`rdf:ID`, `rdf:about="#…"`,
  `urn:uuid:`). `scripts/relicapgrid`'s export tests compare each file and its exports as
  RDF graphs.
- Import the two families into **separate** `CimSpecification`s (shared `or_insert`
  prefix map; both bind `cim` and `base` differently).

### Runtime loading (RDFS and SHACL)

Behind features `dynamic-schema` (`cimmodel::schema_source`) and `dynamic-shapes`
(`cimvalidation::shape_source`, which enables `dynamic-schema`); both off by default, on for
`cimox` and `cimoxide-py`. Resolution: explicit `load_from` > `CIMOXIDE_PROFILES` (a
`PATH`-style list of directories, searched by `cimschema::profile_file::Pool`) > generated.
Class tables, shapes, manifests and PROF all come from the same files. A file's family and
role come from what it declares, never from its directory or name
(`cimschema::profile_file`): the `owl:versionIRI` prefix (`Family::ontology_prefixes`), the
`cim:` namespace it binds, and for NC `ap-val` manifests. A directory serves each family
whose files it holds. An explicit `load_from(dir)` of a SHACL directory finds its manifests
in `dir` or a directory in it, and the PROF and RDFS in `dir`'s parent or a directory in it;
another family's RDFS where its repository would sit. Bad paths warn and fall back.

`postprocess` in `cimschema` is mandatory for both build-time and runtime parsing.
`cimmodel/tests/dynamic_schema.rs` and `cimvalidation/tests/dynamic_shapes.rs` compare
runtime and generated tables entry by entry — the class-table loader is a second code path
that can drift from `classes_gen.rs`.

### Shape tables

Both families validate through `bag.rs` over a shape table; a `bag::Source` keeps each
family's shapes on its own elements. CGMES ships no per-profile manifests, so
`cimschema::shacl::cgmes_manifest` writes the file → tag mapping (`"EQ"`, `"SSH!NS"` for
not-solved on the merged dataset, `"X:SV"` for cross-profile, `"HDR"`, `"COMMON"` under
`--common`). NC reads the manifests it ships (in `NCP/SHACL/Validation/`). Profiles are detected from
the header (`md:Model.profile` / `dcterms:conformsTo`) via `PROF/`; no header, nothing runs.

Semantics to preserve:
- A concrete `sh:targetClass` matches that class only; an abstract one expands to concrete
  descendants (`Resolver::targets_of`). The APL is written for literal matching; widening
  concrete targets added ~14k spurious findings.
- `sh:closed` on an abstract class governs descendants except those below a class with its
  own closed shape in the same file (`Resolver::closed_concrete`).
- `sh:datatype` and `sh:nodeKind` are real checks against the text as written.
- `sh:in` values are keyed like a decoded `rdf:resource` (after the last `#`).
- `sh:class` holds if any type of a merged element is an instance; `sh:in` on an `rdf:type`
  path (`RefClass`) tests every type.
- In the per-file phase a class check reads the referenced object's types from the file;
  if the file lacks it, NC shapes read them from the other files given (`validate_files`
  passes the set), CGMES shapes stay silent. NCP's value types list every reachable class
  (`cim16:`/`cim17:`/`cim:`/`nc:`); CGMES's per-profile ones list only their own profile's
  classes (`sv:SvStatus.ConductingEquipment`: the two converters) and fail ~31k times on
  the test configurations when read across files. The cross-profile files check CGMES types.
- Paths are **not** verified against the class table (data may carry keys the table lacks).
- Stepping a `Path::Chain` from an absent element makes the checks silent.
- `sh:minCount` on `IdentifiedObject.mRID` skips a CGMES element no file defined (`rdf:ID`),
  only described (`rdf:about`; `Element::defined`): the SSH SHACL asks every `cim:Equipment`
  for an mRID the EQ file writes. NC defines objects with `rdf:about`, so NC is exempt.
- A finding is reported once per element and rule. Its `property` is the path's first field
  key, `^Field` when inverse. `sh:targetNode` + `[ sh:inversePath rdf:type ]` (instance
  counts) is hand-written in `sparql/`, labelled `^rdf:type`.
- Resolution happens once at table build, never per element.
- `sh:Info` is advisory and excluded from `cimox validate`'s exit code.
- Not covered (reported as skips): the 119 `cim16:`/`cim17:` NC target classes.

Walks over ≥20,000 elements run on threads (`cimvalidation/src/par.rs`, `std::thread::scope`)
in contiguous runs concatenated in order, so output is byte-identical to one thread. Unit
tests on small fixtures don't exercise the split; compare `cimox` output on real data. Threads
go through `par.rs`: wasm32-unknown-unknown compiles `std::thread` and panics when it is used, so
there everything runs in turn (`HAS_THREADS`), and `cimoxide-model` and `cimoxide-validation` must keep
running on it, not only compiling.

NC specifics: the Complex files are imported only by the `ALL` manifest
(`resolve::MERGED_PROFILE`) and run once on the merged dataset (`validate_nc_merged`). NCP's
35 `sh:sparql` constraints and two `sh:SPARQLTarget` shapes are hand-written in
`sparql/nc.rs`, with departures from the SPARQL commented at each rule.
`cimvalidation/tests/nc_sparql.rs` breaks and fixes each. `ClassCount` is `sh:Info` on
every class, so tests asserting a clean NC dataset filter `sh:Info`.

### Checking a validation change

Compare `cimox validate --common --quality --format json` before and after as multisets of
`(object_id, rule_id, property)` across the CGMES test configurations, and on copies mutated
to trigger the touched rules. Time with alternating before/after runs in one session; a
difference under ~5% means nothing until an independent A/B reproduces it (cross-run drift
has been measured at 20% for identical code).

### `cimoxide-lsp`

`cimlsp` over stdio (`lsp-server`/`lsp-types`, no async runtime). A *model set* is every CIM
XML file in a document's directory, or the files the user chose (`cimoxide/setFiles`, from the
extension's `src/modelSet.ts`; `validate::SetKey`), which then leave their directories' sets;
open buffers take precedence over disk; it is
validated with `validate_files` + `combined_config`, as `cimox validate` does, on a worker
thread with a 300 ms debounce, on open and save, and on `workspace/didChangeWatchedFiles` (the
extension watches `**/*.xml`) for a set validated or open: VS Code hands no file over 50 MB to an
extension, so the server sees neither its opening nor its saving, nor that of a file an edit
changed unopened. The extension saves every edit of the server's (`src/applyEdit.ts`), those VS Code makes
itself too (the editor's rename and quick fixes), as one left unsaved in an unopened file goes unseen. The decoder keeps no positions, so `cimview::index` makes its
own quick-xml pass per document (ranges of elements, fields, `rdf:resource` values; mRID =
text after the last `#`, as in `decode.rs`), in `cimview::text`'s positions (UTF-16 columns, as
LSP's; `cimoxide-lsp/src/index.rs` converts). A per-file finding is placed only in the file it
was found in (`validate_files_traced`). Each diagnostic's `data` carries `object_id`
and `property`; its `code` is the `rule_id`. Diagnostics must stay equal to
`cimox validate --format json` as sets of `(object_id, rule_id, property)` per directory.

The editor helps with the text (hover, completion, definition, references, outline, quick fixes,
rename); the model tree is where the model is edited, in files of any size: deleting and adding are
the tree's alone (`cimoxide/delete`, `cimoxide/add`), *Fix…*, *Rename mRID…* and *Referenced by…*
(`cimoxide/referrers`, `edit::referrers`) its versions of the editor's. Rename (an mRID) and
deleting are text edits over the set's files as they are now: an open
buffer, else the file on disk with the set's index of it (`cimview::edit`, files named by their URLs,
which `src/edit.rs` makes LSP workspace edits of). An mRID is the end of
the value written, so only that suffix is replaced; a deletion takes whole lines; the extension asks once
(a modal with the counts), then makes it. The tree's *Fix…* and *Rename mRID…* go through
`cimoxide/fixes` (the quick fixes' core, `fixes` in `main.rs`, for an object's findings, kept per
object in `ModelSet::findings`, and `edit::reference_fixes` for references to nothing or to what the
set lacks, which no finding reports) and `cimoxide/rename`, from the files on disk, so they work where
the editor's do not: in a file over 50 MB, which VS Code hands no extension. Deleting with dependents takes the object's
subtree in the tree's containment (`Tree::descendants`). A finding whose `property` the object
writes in no file gets a quick fix adding it (`edit::add_missing`): to the file writing the object
whose header profile is among the attribute's `origins`, after its last field, in its line ending;
the action's command `cimoxide.select` (registered by the extension) selects the value. For a
reference, `edit::candidates` ranks the objects of the range class: linked to the object first
(naming what it names with its other fields, or named by it), then by containers shared with the
object (where the candidate is, or the objects naming it with the same field), then use; the same
ranking feeds the `rdf:resource` completion (`candidates_rank_what_the_data_names` pins the
MicroGrid hit rates). Adding an object (`cimoxide/addable`, `cimoxide/add`, `edit::add`): the
classes of the parent's family with a `CONTAINED` field ranging over the parent's class, of the
profiles the set declares; written with a v4 UUID from random bytes its caller draws (cimlsp's from
`RandomState` and the clock, no dependency; wasm has neither) in the
non-SSH file whose profile carries the class (the parent's own first), after the last element
there of an object the parent holds, plus an empty `rdf:about` in the SSH file when the class is
in SSH. No mandatory fields: the findings ask for them, and the quick fixes add them.
Equipment in a voltage level or bay cimlsp adds with `cimview::topology::add`, terminals and nodes
included, as the drawing shows only what is wired. The drawing itself edits nothing but positions.

A DL diagram as drawn is `cimview::page` (`cimoxide/page`): every object with its points as the diagram has
them, against the grid's `Layout` of the same diagram, which has one node for each substation. A page is built
with the grid, while the set's objects are at hand, and served one at a time; `cimoxide/grid` lists under
`pages` those that draw anything inside a substation. A symbol's direction and size come from where its wires
end, as `DiagramObject.rotation` is often left at zero. The page is `src/webview/page.ts`, on a canvas of its
own: thousands of polylines that join no two nodes are no graph for Cytoscape. They are stroked in one path for
each style, and labels are chosen when the view comes to rest.

`cimview::overview` lays such a page out itself, for the layout `auto`: single-line diagrams placed as the
schematic has their substations, on its lattice stretched to a table, lines in channels between rows and
columns. It is made from the `Grid` alone, when asked for, so validation does not pay for it (RealGrid: 1 s).
`auto:<layout>` is the part of the grid a layout places, about where it has it; `cimoxide/schematic` the same with a
box for each substation.

Moving is worked out in the webview (`src/webview/move.ts`), for the page, the boxes and a substation alike:
what ends at a moved item follows, by an item's `ends`, which the server takes from the terminals and not
from where lines happen to meet. `cimoxide/changeDiagram` then changes the points of those diagram objects
alone, so that a diagram made elsewhere keeps its IDs, names and exact positions. Only a substation laid out
automatically has its wires routed anew, by `cimoxide/reroute`.

Converting (`cimoxide/convert`, `src/convert.rs`; the extension's `src/convert.ts`) runs `cimimport` on a
file, or on the CGMES 2.4.15 set a file is of, into the directory the client names, on a thread of its own as
a large grid takes seconds. Files already there come back as `exist` with nothing written, for the client to
ask and send again with `overwrite`; a set is never written over itself. The 2.4.15 warning's `code`
(`validate::CGMES_2_4`) is what its quick fix, and the extension, know it by. The extensions of the formats are
in `src/convert.ts` and in `package.json`'s menu besides `cimimport::Format`, and an extension that adds to a file (`cimimport::adds`) in both too.

The grid and the tree are in `cimoxide-view`, which `cimlsp` serves, and which runs on wasm as well (gridox-web
draws them in a browser), so threads stay out of it. Where an object is written is not in the data: a view asks its
caller, through `cimview::Locations`, which `ModelSet` answers with a document and range.

`cimoxide/grid` (`cimview/src/grid.rs`) answers the set's grid at substation level as last validated:
substations, and boundary points no substation holds, as nodes; equipment whose terminals reach
two of them as edges; each finding counted on its object's node or edge (`elsewhere` if none).
It is built from the set's datasets before validation consumes them. Each DL diagram and each GL
coordinate system is a layout: a node is at the mean of the points of the objects it holds (else of
its lines' ends), an edge follows its line's points. The automatic layout is computed here too (`cimview/src/layout.rs`:
each component by PivotMDS, which keeps graph distances, then local Fruchterman–Reingold with
repulsion only between nodes in neighbouring grid cells; linear, deterministic on one target; the tests check
distance faithfulness on a ring and a lattice), as Cytoscape's `cose` is quadratic and hangs on
RealGrid, and a force layout alone, multilevel included, leaves it folded; inside a
substation the view still runs `cose`, which boxes the voltage levels. `cimoxide/substation` answers what one
substation holds, built with the grid: its equipment and the connectivity (else topological) nodes
their terminals end at, by voltage level, a terminal as a link; equipment reaching other nodes as
an item with its far ends; switch states and `inService`. A finding counted on the substation's node
goes to the item its object stands for (the reference `place` followed), else to the substation
itself, so the two add up to the node's count (`micro_grid_inside` checks this).

`cimoxide/tree` (`cimview/src/tree.rs`) answers the set's objects as a tree, a level at a time by key, built
with the grid from the same model: Geographical, each object under the target of the first
`CONTAINED` field it writes, from the regions and containers no container holds; Operational, the
areas; Not contained, the rest of that forest by class, so Geographical and Not contained hold each
object once; By class, every object. A parent the set lacks is an object of its own. Each node
counts its subtree's findings; a level of more than `PAGE` children is split by class, then in
pages. Each object carries `Grid::reveal`, where the grid view shows it. `Tree::search` matches names and mRIDs
over every object (`cimoxide/search`, the tree's search; `cimoxide/treePathOf` reveals a hit by id,
for files no editor has). `Tree::path` gives the keys
down to an object, those class groups and pages included (`cimoxide/treePath`, for the view to
reveal the object at the cursor), and `Tree::containers` the outline's container labels
(`micro_grid_tree`).

`npm test` in `editors/vscode/` runs `test/suite.ts` in a downloaded VS Code with the extension on a
copy of MicroGrid (needs `server/cimlsp`; `xvfb-run` without a display; `vscode.yml` runs it on
Linux before anything is published): activation and the tree through the client, the tree's icon
files, the tree's delete, fixes, rename, search and *Referenced by*, a quick fix, rename, the grid
panel. `activate` returns the model tree and the server's requests for it. `npm run screenshots`
(`test/screenshots.ts`) takes the README's screenshots the same way, on MicroGrid and RealGrid, into
`screenshots/` (ignored): headless on Linux, through the DevTools protocol, reduced to 256 colours
(`upng-js`) but for RealGrid's grid.

The extension (`editors/vscode/`, TypeScript, `vscode-languageclient`) passes settings as
initialization options and schema directories as `CIMOXIDE_*` environment variables, and
restarts the server on any `cimoxide.*` change. It claims CGMES and NC files as the language
`cimxml` (`src/claim.ts`, `cimoxide.claimFiles`), so XML extensions in general leave them alone:
an `xml` document switched on open when its head names what `decode::is_cim` looks for (no file
pattern tells them apart); its grammar includes `text.xml`. The client attaches to both ids. *Show grid* draws `cimoxide/grid` in a webview
(`src/gridView.ts`; the page is `src/webview/grid.ts`, Cytoscape.js bundled by esbuild into
`dist/grid.js`, as webviews load nothing from the network). Equipment symbols (after IEC 60617,
drawn on a 16-px grid) are in `src/symbols.ts`, shared by the page (an SVG data URI per item, in
its voltage's colour) and the tree (icon files `build-symbols.js` writes into `dist/symbols/` at build
time, light and dark: VS Code loads tree icons only from trusted folders such as the extension's,
not its storage). The *CIM Model* Explorer view
(`src/modelTree.ts`) draws `cimoxide/tree` for the active editor's set; its findings badges are
a `FileDecorationProvider` on the items' `cimoxide-tree:` resource URIs, which carry the counts.

### `cimoxide-mcp`

`cimmcp`: MCP over stdio as newline-delimited JSON-RPC, hand-written in `src/main.rs` (no
async runtime, no MCP SDK). Tools in `src/tools.rs`, output plain text with a `limit`; all read
but `convert` (a MATPOWER, UCTE, PSS/E, DGS, IIDM or pandapower file through `cimimport::convert`, a CGMES 2.4.15 directory through `cimimport::cgmes24`, its profiles written into a
directory of their own, by default named after the source beside it) and `export` and `edit`, which write `to_xml_for_profile`/`to_xml` output to a file inside the
workspace (never over one unless `overwrite`, never over a model set's own file), or return it
when short; `format: "json"` writes instead every object of `entries` and `foreign`, as
cimoxide-py gives them. `edit` applies its changes to a fresh decode of the set, in JSON element form through
`CimDataset::element_from_json` as cimoxide-py's `__setitem__` does; edits never live in the session. `src/session.rs` caches each model set (a directory's CIM files, as for `cimlsp`, or the
files and directories a tool's `files` lists) until a file's mtime changes; the SPARQL store, the
files that wrote each object (`rdf:ID` or `rdf:about`, for `get_object` and `conflicts`) and each
validation configuration's findings are built on first use. `validate` reports what `cimox validate` does
(`tests/protocol.rs` compares them). `cimmodel::decode::is_cim` decides which files belong,
shared with `cimlsp`. The extension registers it through
`lm.registerMcpServerDefinitionProvider` with `--dir <first workspace folder>` (VS Code
≥ 1.101) and `--set-file <workspace storage>/model-set.json`, which the extension keeps listing
the model set chosen; a tool given neither `path` nor `files` reads that set, the file read on
every call, so a change needs no restart.

## Codegen Stability Tests

`cimgen/tests/codegen.rs` hashes generated output: `cimmodel_codegen_stable`,
`nc_classes_codegen_stable`, `cgmes_shapes_codegen_stable`, `nc_shapes_codegen_stable`.
For an intentional generator or schema change:
1. Run the tests; the failure message shows the new hash
2. Update the `assert_eq!` hashes
3. Regenerate with `cargo run -p cimoxide-gen`
4. Commit hashes and generated files together

## Releasing

Version, license and internal dependency versions live once in the root `Cargo.toml`
(`[workspace.package]`, `[workspace.dependencies]`). Pushing a `v*` tag runs `release.yml`
(cimox binaries; cimlsp ships in the VS Code extension, cimmcp there and through PyPI and crates.io), `pypi.yml` (the `cimoxide` bindings, and the
`cimoxide-mcp` wheel: `cimmcp` as a maturin `bindings = "bin"` wheel for Linux x86_64 only, for
`uvx --from cimoxide-mcp cimmcp`; its version comes from the workspace) and `crates-io.yml` (trusted publishing from the
`crates-release` environment; runs `make generate`, hence `--allow-dirty`; dry-runnable via
`workflow_dispatch`). Publishing goes through `scripts/publish-workspace.sh`, which skips
`name@version` pairs already on crates.io and sleeps through 429 rate limits, so a stalled
run can be re-run as-is.

`vscode.yml` builds `cimlsp` and `cimmcp` for three targets (Linux x64 as static musl, Windows x64, macOS arm64), packages one VSIX per
platform and publishes them to the Visual Studio Marketplace and Open VSX through trusted
publishing (`vsce --oidc`, `ovsx --trusted-publishing`; no stored tokens). `editors/vscode/package.json`'s version is
bumped by hand with the workspace's; the workflow fails when they differ.
