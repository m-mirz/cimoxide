# cimoxide

Rust tooling for CGMES CIM data: decoding, SHACL validation, conversion and SPARQL, driven by class and shape tables generated from the ENTSO-E schemas.

## Usage

### `cimox`

The command-line tool: `cargo install cimoxide-cli`, or the binaries on each release.

```bash
# Decode RDF/XML and print element counts (--json for machine-readable output)
cimox import [--json] <xml-files...>

# Convert RDF/XML <-> JSON; --profile splits XML output per CGMES profile into a directory
cimox convert --to json <xml-files...> [--out <output.json>]
cimox convert --to xml <input.json> [--profile EQ,SSH] [--out <output.xml|dir/>]

# Convert MATPOWER cases (.m), UCTE-DEF files (.uct), PSS/E files (.raw, versions 32, 33 and
# 35, and .rawx, with the sequence data of a .seq and the dynamic data of a .dyr named too, or
# beside it by the same name), PowerFactory files (.dgs), PowSyBl networks (.xiidm, .jiidm) and
# pandapower networks (.json, as its to_json writes them) to CGMES 3.0: <stem>_EQ.xml, _SSH, _TP,
# and _SV, _SC, _GL, _DL, _DY and _PH where the file has their data, into --out (default .), or one
# <stem>.zip; the notes go to stderr.
# What CGMES has no place for (a MATPOWER case's costs, the series part of a
# PSS/E FACTS device, a PowerFactory machine's droop) goes beside them to <stem>.source.json, by the
# mRIDs of the objects it belongs to, with the source's own names and units, unless --no-source is given
cimox convert <case.m | file.uct | file.raw [file.seq] [file.dyr] | file.dgs | file.xiidm | file.jiidm | net.json ...> [--out <dir/>] [--zip]
              [--no-breakers] [--no-name-grouping] [--time <2026-01-01T00:00:00Z>]
              [--no-source]

# Convert a CGMES 2.4.15 model set, boundary files included, to CGMES 3.0. mRIDs and file names
# stay; what changed or has no place in 3.0 goes to stderr, and its values to
# cgmes3.source.json. Dynamics files are left out.
cimox convert <xml-files...> --out <dir/> [--zip] [--no-source]

# Run SHACL + SPARQL validation
cimox validate [--profiles EQ,SSH,...] [--solved] [--not-solved]
               [--common] [--quality] [--silence rule1,rule2]
               [--format text|json|sarif] <xml-files...>

# Run a SPARQL 1.1 query over the merged input files
cimox query --query "SELECT ..." | --file <query.rq>
            [--format text|json|csv|tsv] <xml-files...>
```

| `validate` flag | Effect |
|---|---|
| `--profiles EQ,SSH,...` | override the auto-detected profile list |
| `--solved` / `--not-solved` | force the solved/unsolved variant of cross-checks |
| `--common` | enable cross-profile common checks |
| `--quality` | enable the 14 CIMdesk quality checks (see below) |
| `--silence rule1,rule2` | suppress specific `rule_id`s |
| `--format text\|json\|sarif` | output format (default `text`) |

In `text` mode the exit status is `2` if any violation or warning is found (`sh:Info` is
advisory); `json` and `sarif` always exit `0`. `sarif` writes
[SARIF 2.1.0](https://docs.oasis-open.org/sarif/sarif/v2.1.0/) for code-scanning tools: one
result per finding, the object as a logical location and every file and line that writes it
as a physical location (`sh:Violation` → `error`, `sh:Warning` → `warning`, `sh:Info` → `note`).

### Editor support: `cimlsp` and the VS Code extension

`cimlsp` (crate `cimoxide-lsp`) is a language server over stdio for CGMES and NC RDF/XML:

- **Diagnostics** — the findings of `cimox validate`, over the *model set* a document
  belongs to: every CIM XML file in its directory, open buffers in place of the files on
  disk. A finding shows on every file that writes its object, at the field it is about.
  Runs on open and save, and while typing with `onType`.
- **Hover** on a class, an attribute or an `rdf:resource`; **go to definition** and **find
  references** across the model set; a document **outline**; **completion** of a class's
  attributes (inherited included) and of classes.

Initialization options: `{"common": bool, "quality": bool, "silence": [rule ids],
"onType": bool}`; schemas come from `CIMOXIDE_PROFILES` as for `cimox`. Any LSP client can run it (`cargo install cimoxide-lsp`, or the binaries on each
GitHub release).

The VS Code extension in `editors/vscode/` bundles `cimlsp` per platform and is published to
the Visual Studio Marketplace by `.github/workflows/vscode.yml`. To try it
locally:

```bash
cargo build --release -p cimoxide-lsp -p cimoxide-mcp
cd editors/vscode && npm ci && mkdir -p server && cp ../../target/release/{cimlsp,cimmcp} server/
npx vsce package --target linux-x64      # then: code --install-extension cimoxide-*.vsix
```

or open `editors/vscode/` in VS Code and press F5 (with `cimoxide.server.path` pointing at
`target/release/cimlsp`).

### Chat about a model: `cimmcp`

`cimmcp` (crate `cimoxide-mcp`) is a [Model Context Protocol](https://modelcontextprotocol.io)
server over stdio, so an LLM chat can answer questions about a model set — "which generators
are in BE and what is their P?", "why does this line fail validation?". Its tools read, but
for `convert`, which writes a converted model set into the workspace:

| Tool | |
|---|---|
| `list_model_sets` | directories holding CIM files, with each file's profiles |
| `summary` | a set's files, model headers and object counts by class |
| `find_objects` | search by class (abstract classes included), name/mRID text and attribute value |
| `get_object` | one object's fields, references resolved, and what references it |
| `validate` | the findings of `cimox validate`, by rule, filterable |
| `sparql` | a SPARQL query over the merged CGMES data |
| `describe_class` | a class's, attribute's, enumeration's or enumeration value's definition from the ENTSO-E vocabulary, and what a class carries |
| `convert` | a MATPOWER case, UCTE-DEF file, PSS/E `.raw` or `.rawx` file with the `.seq` and `.dyr` beside it, PowerFactory `.dgs` file, PowSyBl `.xiidm` or `.jiidm` file, pandapower `.json` network or CGMES 2.4.15 model set converted to CGMES 3.0, written as a model set of its own, with the conversion's notes |

A model set is decoded once and kept until one of its files changes. `--dir <path>` (else
`CIMOXIDE_MODEL_DIR`, else the working directory) is where relative paths resolve. The VS Code
extension bundles `cimmcp` and offers it to chat (Copilot agent mode) for the workspace; any
other MCP client can run it. It is on PyPI as a binary wheel, so with
[uv](https://docs.astral.sh/uv/) a client starts it with nothing installed first:

```bash
claude mcp add cimoxide -- uvx --from cimoxide-mcp cimmcp            # Claude Code
codex mcp add cimoxide -- uvx --from cimoxide-mcp cimmcp --dir /path/to/models   # Codex
```

Clients configured by an `mcpServers` JSON block (Claude Desktop, Cursor, Windsurf,
Antigravity, …) take `"command": "uvx", "args": ["--from", "cimoxide-mcp", "cimmcp", "--dir",
"/path/to/models"]`. `cargo install cimoxide-mcp` and the VS Code extension's bundled binary work too;
see [`cimoxide-mcp/README.md`](cimoxide-mcp/README.md).

## Repository layout

| Crate | Description |
|---|---|
| `cimgen` | Code generator — reads ENTSO-E RDF/SHACL schemas and emits Rust source |
| `cimmodel` | **Generated** class tables for CGMES and NC, the decoder (`CimDataset` of `Element`s) and JSON/RDF-XML conversion |
| `cimschema` | RDFS and SHACL parser, shared by `cimgen` and the runtime loaders |
| `cimvalidation` | SHACL validation through one interpreter (`bag.rs`) over **generated** shape tables; hand-written `sh:sparql` rules in `src/sparql/` |
| `cimsparql` | SPARQL 1.1 over a decoded dataset, backed by in-memory oxigraph |
| `cimoxide` | Facade re-exporting `cimmodel` (as `model`), `cimvalidation`, `cimimport` (as `import`) and `cimsparql` |
| `cimoxide-cli` | The command-line tool, `cimox` |
| `cimview` | A model set's grid and tree, with findings, as JSON for whatever draws them |
| `cimimport` | Other grid formats into CGMES 3.0 (EQ, SSH, TP, SV, SC where the file has short-circuit data, GL from DGS, IIDM and pandapower, DL from DGS, DY from a `.dyr`, and PH, a file of our own with CIM classes for loads and generators by phase, from pandapower and DGS): MATPOWER `.m` cases, UCTE-DEF `.uct` files, PSS/E `.raw` and `.rawx` files with their `.seq` and `.dyr`, PowerFactory `.dgs` files, PowSyBl IIDM `.xiidm` and `.jiidm` files, pandapower `.json` networks and CGMES 2.4.15 model sets; gives the files, or with `cimimport::read` the objects |
| `cimoxide-lsp` | `cimlsp`, the language server; its VS Code extension is `editors/vscode/` |
| `cimoxide-mcp` | `cimmcp`, the MCP server for chat clients |
| `cimoxide-py` | Python bindings (PyO3, built with `maturin`, outside the Cargo workspace) |

Generated, not to be hand-edited: `cimmodel/src/generated/` and
`cimvalidation/src/{cgmes_shapes,cgmes_profiles,nc_shapes,nc_profiles}.rs`. The 0.3.x crates
`cimoxide-structs`, `cimoxide-decoder` and `cimoxide-convert` were merged into `cimmodel`.

## Profile families

| Family | Schemas | Classes | Supports |
|---|---|---|---|
| CGMES | `CGMES/RDFS` | 446 | decode, validate, convert, query |
| NC (Network Codes) | `NCP/RDFS` | 596 | decode, validate |

The two share 164 class names (`Terminal`, `Equipment`, …) but these are different classes —
NC's carry attributes CGMES lacks, such as `Equipment.networkAnalysisEnabled`. Both use the
prefix `cim`, so only the XML namespace tells them apart:

```xml
<!-- CGMES -->                            <!-- NC -->
xmlns:cim="http://iec.ch/TC57/CIM100#"    xmlns:cim="https://cim.ucaiug.io/ns#"
```

The decoder resolves `(namespace, local name)`, falling back to the bare local name for
unrecognised namespaces, as real files need.

### Working with elements

Every element is an `Element`: its class, its mRID, and its fields as written, keyed
`Class.attr`. There are no generated types; attributes a class does not declare and values
that do not parse are kept. NC classes carry an `nc:` prefix, so `by_type["Equipment"]` and
`by_type["nc:Equipment"]` never collide:

```rust
let ds = CimDataset::decode_file(Path::new("contingencies.xml"))?;
for mrid in &ds.by_type["nc:OrdinaryContingency"] {
    println!("{} {:?}", mrid, ds.entries[mrid].get_str("IdentifiedObject.name"));
}
let line = &ds.entries["_line1"];          // a CGMES ACLineSegment
let r: Option<f64> = line.get_f64("ACLineSegment.r");
let terminals = line.get_refs("ACLineSegment.Terminals");
```

On RealGrid (189,000 elements) `cimox import` takes 0.78 s and 350 MB peak.

### Loading schemas and shapes at runtime

Class and shape tables are compiled in, but `cimox` and the Python bindings can load either
from the ENTSO-E files instead, so a new profile version is a data load, not a recompile:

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

| Cost (`scripts/bench_schema_source.sh`, `bench_shape_source.sh`) | From RDFS | From SHACL |
|---|---|---|
| Startup, per process | +25 ms | +163 ms |
| Throughput | decode +3.5% | validate unchanged (±2%) |
| Peak RSS | +6.2 MB | +51 MB |

Cross-run drift in these benches has been measured at 20% for identical code, so a difference
under ~5% needs a second independent A/B before it means anything.

## SHACL Validation

`cimgen` resolves the SHACL Turtle files into shape tables (`cgmes_shapes.rs`: 849 shapes,
18,681 checks; `nc_shapes.rs`: 2,014 shapes, 14,889 checks), which `cimvalidation/src/bag.rs`
interprets element by element. On RealGrid `cimox validate` takes about 1.4 s. Which file
applies to which profile comes from NCP's manifests for NC and from
`cimschema/src/shacl/cgmes_manifest.rs` for CGMES, which ships none. Profiles are detected
from the file header (`md:Model.profile`, or NC's `dcterms:conformsTo`); a file without one
is not validated.

- A concrete `sh:targetClass` matches that class only; an abstract one (3 of 1,487 CGMES
  targets) matches its concrete subclasses. Data carries no `rdfs:subClassOf`, and the APL
  is written for literal matching.
- `sh:datatype`, `sh:nodeKind` and `sh:closed` are checked against the text as written, so a
  malformed number or an undeclared property is reported.
- A finding is reported once per element and rule.
- The SSH rule `IdentifiedObject.mRID-cardinality` applies only to elements written as
  `cim:Equipment` (9,070 on RealGrid). Its rule id is shared by every profile, so `--silence`
  hides a missing mRID in EQ too.
- The 186 CGMES `sh:sparql` constraints and NCP's 35 are hand-written in
  `cimvalidation/src/sparql/`. NCP's Complex files run once on the merged dataset.
- Not covered for NC, reported as skips: 119 `cim16:`/`cim17:` target classes.

### Simplification rules applied during import

Specific to this tool; they may not hold for other engines.

| Rule | Constraint removed / rewritten | Reason |
|------|-------------------------------|--------|
| 3 | `sh:minCount 0` | Vacuously true |
| 4 | `sh:minCount 0` + `sh:maxCount 1` → `sh:maxCount 1` | Rule 3; the upper bound stays as a duplicate check |
| 5 | `sh:minCount 1` + `sh:maxCount 1` → `sh:Required` | "Exactly one", checked once |
| 6 | single-value `sh:in` → `sh:hasValue` | Equivalent |

(Rules 1, 2 and 7 used to drop `sh:nodeKind`/`sh:datatype`; both are now kept.)

### Skipped constraints

From `cargo run -p cimoxide-gen -- --skip-report`; the total matches the `Skipped` column of
the profile table below.

| Count | Category | Reason |
|------:|---------|--------|
| 178 | SPARQL-derived | `sh:sparql` constraints and `sh:SPARQLTarget` targets; hand-written instead (counted per `(property, component, sh:name)` entry, so not 186) |
| 2 | Instance count of a class | `sh:targetNode` + `[ sh:inversePath rdf:type ]`; hand-written (`GeographicalRegion-EQ__4`, `TopologicalIsland-instance`, plus `All-HGEN2`) |
| 6 | Target class not in the schema | Upstream defects (see below), or rule labels used as classes, all backing hand-written `sh:sparql` rules |
| 3 | Unresolvable value list | Upstream defects: `cim:CSConverter` (×2), empty `sh:in ()` |
| 7 | `sh:nodeKind` on compound/`rdf:type` paths | Blank-node-ness is not visible after decoding; the class half is checked |
| **196** | **Total** | |

cimgo covers the same 74 TTL files and also counts 12,269 non-`sh:sparql` constraints;
compare per file with the `PERFILE` lines of `--rule-report`:
`awk -F'\t' '{print $2, $5}'` on each tool's sorted `grep PERFILE` output, then `diff`.

### Upstream SHACL TTL defects

| File | Rule / shape | Defect |
|------|------|--------|
| 302 Dynamics Complex | `C:302:DY:GovHydroIEEE0.pmin:valueRangePair` | `sh:lessThan cim:GovHydroIEEE.pmax` — should be `GovHydroIEEE0.pmax` |
| 302 Dynamics Complex | `C:302:DY:PFVArType1IEEEVArController.vvtmin:valueRangePair` | `PVFArType1…` — should be `PFVArType1…` |
| 302 Dynamics Complex | `C:302:DY:ExcDC1A.efdmin:valueRangePair` | `ExcDC1A.edfmax` — should be `efdmax` |
| 302 Dynamics Complex | `C:302:DY:PssIEEE4B.vhmin:valueRangePair` | `PssIEEE4V.vhmax` — should be `PssIEEE4B.vhmax` |
| 600-2 Dynamics InverseAssociation | `SynchronousMachineDynamics.CrossCompoundTurbineGovernorDyanmics-cardinality` | class misspelt `Dyanmics` |
| 600-2 Dynamics InverseAssociation | `SynchronousMachineDynamics.CrossCompoundTurbineGovernorDynamics-cardinality` | no such field; RDFS has `High`/`LowPressureSynchronousMachineDynamics` |
| 600-2 Dynamics InverseAssociation | `CsConverter.CSCDynamics-cardinality` | `CSCDynamics.CsConverter` — RDFS spells `CSConverter` |
| 600-2 Dynamics InverseAssociation | `VCompIEEEType2.GenICompensationForGenJ-cardinality` | RDFS spells `VcompIEEEType2` |
| 600-2 Dynamics InverseAssociation | `WindContQIEC.WindTurbineType3or4IEC-cardinality` | RDFS spells `WIndContQIEC` |
| 600-2 Dynamics InverseAssociation | `sh:targetClass` list | `cim:GovHydroIEEE1` does not exist |
| 457 Dynamics CrossProfile (×2) | `CSCDynamics.CSConverter-valueType` | `sh:in (cim:CSConverter)` — class is `CsConverter` |
| 301 Operation Complex | `C:301:OP:AccumulatorValue.value:valueRange` | field removed in CGMES 3.0 |
| 600-2 Operation Simple | `Measurement.Terminal-valueType` | empty `sh:in ()` |
| 600-2 SV Simple | `SvStatus.ConductingEquipment-valueType` | `sh:in` lists only `CsConverter`/`VsConverter`; cimoxide runs it per SV file, where it is silent |

### SHACL Rules by Profile

From `cargo run -p cimoxide-gen -- --rule-report` (grouping: `ttl_group_label` in
`cimgen/src/shacl/ttl_report.rs`). "Checks" counts distinct `(path, component, sh:name)`
patterns in the table; "Total" is every non-`sh:sparql` constraint in the group's TTL files.
The table checks 98.4% of them.

| Profile Group | Checks | Skipped | Total |
|---------------|-------:|--------:|------:|
| Equipment (EQ) | 1135 | 66 | 1201 |
| Steady State Hypothesis (SSH) | 226 | 39 | 265 |
| Dynamics (DY) | 9770 | 43 | 9813 |
| State Variables (SV) | 130 | 12 | 142 |
| Short Circuit (SC) | 326 | 7 | 333 |
| Common / AllProfiles | 161 | 23 | 184 |
| Topology (TP) | 45 | 3 | 48 |
| DiagramLayout (DL) | 87 | 1 | 88 |
| Operation (OP) | 193 | 2 | 195 |
| **Total** | **12073** | **196** | **12269** |

### SPARQL Check Coverage

`sh:sparql` constraints are implemented as hand-written functions in
`cimvalidation/src/sparql/`, each tagged with the source rule's ID and name. `--rule-report`
resolves the call graph from each group's `validate()` and matches the resulting
`Violation.name`s against the TTL files' `sh:name`s (split on `|`, so counts are per rule
name, not per shape). Re-run it after changing checks. `C:600:ALL:NA:PROF10` counts toward
Common without TTL backing.

| Profile Group | Implemented | TTL Total | Coverage |
|---------------|-------------:|----------:|---------:|
| Equipment (EQ) | 68 | 68 | 100.0% |
| Steady State Hypothesis (SSH) | 39 | 39 | 100.0% |
| Dynamics (DY) | 40 | 40 | 100.0% |
| State Variables (SV) | 11 | 11 | 100.0% |
| Short Circuit (SC) | 7 | 7 | 100.0% |
| Common / AllProfiles | 16 | 16 | 100.0% |
| Topology (TP) | 3 | 3 | 100.0% |
| DiagramLayout (DL) | 1 | 1 | 100.0% |
| Operation (OP) | 1 | 1 | 100.0% |
| CIMdesk quality | 15 | n/a | n/a |
| **Total** | **186** | **186** | **100.0%** |

### The profiles' own queries (`--sparql`)

`cimox validate --sparql` runs the constraints' `sh:select` queries as written, with oxigraph
through `cimsparql`, in place of the hand-written rules they cover; `--sparql=both` keeps the
hand-written findings and lists on stderr where the two disagree. Python:
`validate_files(..., sparql=True)`. The queries come from the files `CIMOXIDE_PROFILES` names
(220 constraints in `CGMES-AP` and `NC-AP`); behind the `sparql-shapes` feature of
`cimoxide-validation`, on in `cimox` and the wheel.

```bash
CIMOXIDE_PROFILES=CGMES-AP:NC-AP cimox validate --sparql=both model/*.xml
```

A model's files go into one store as their merge, where a triple two files both state counts
once, and an NC file also into a named graph of its own for the rules run on each file.
CGMES's constraints run on the merge, as ENTSO-E's reference
validation runs the Complex files they sit in, gated by their file's profile and solved state
(`cgmes_manifest::sparql_tags`); NC's follow its manifests, per file or on the merge. `$this`
is joined with the shape's targets, matched literally, and `$PATH` replaced by its path, so a
query runs once. On merged RealGrid the 105 that apply take 5.9 s; the store holds the model a
second time.

The hand-written rules stay the default: several queries cannot report what their description
says, and those rules implement the description. `cimvalidation/tests/sparql_shapes.rs` runs
both on the rules' fixtures and the CGMES conformance sets and fails on any difference not
listed with its reason. Of the 25 listed, 15 queries can never fire (misspelt or undefined
names such as `SvVoltage.ToplogicalNode`, `STRENDS(str(?value), ".")` for a whole number,
contradictory filters, grouping by the counted terminal), 1 checks less than it describes, 5
reach the topology only through ConnectivityNodes, 3 read the rule differently (the focus, the
solved state, per file), and 1 is a duplicate id the decoder merges.

### CIMdesk quality checks (`--quality`)

`cimvalidation/src/sparql/quality.rs` implements 14 checks not in the CGMES SHACL files
(the coverage table shows 15 names because `quality:Conductor.noLocation` covers AC and DC
lines separately).

| Class | Check |
|-------|-------|
| *(global)* | No `TapChangerControl`s / `RegulatingControl`s / `ShuntCompensator`s found |
| *(global)* | No `Location` objects associated with line segments |
| `Substation` | No child `VoltageLevel`s |
| `ControlArea` | No child objects |
| `ACLineSegment` | `x / r` ratio too large |
| `BaseVoltage` | Two instances share the same `nominalVoltage` |
| `PowerTransformer` | Both ends have the same `nominalVoltage` |
| `ConnectivityNode` | Only one `Terminal` connected |
| `Disconnector` | Connects nodes in different `VoltageLevel`s |
| `ConformLoad` | Not in the same `EquipmentContainer` as its `TopologicalNode`s |
| `RegulatingControl` | Target voltage 10–20 % off the regulated node's `nominalVoltage` |
| EQBD `BaseVoltage` | MRID not listed in the equipment boundary dataset |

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
`urn:uuid:` (non-UUIDs onto `http://cimoxide/id/`). Every field becomes a quad, including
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
Known limitation: exporting a *merged* dataset to EQBD emits every boundary-class instance,
since the EQ/EQBD split is per instance. Round-tripping a single EQBD file is exact.

## Development

```bash
git clone --recurse-submodules <url>      # or: git submodule update --init --recursive
cargo build
cargo test                                # requires submodules
cargo run -p cimoxide-gen                 # regenerate cimmodel and cimvalidation
cargo bench -p cimoxide-model [--bench real_grid -- import]
```

Benchmarks (`cimmodel/benches/real_grid.rs`) use RealGrid from `CGMES-Test-Configurations`;
set `debug = true` under `[profile.bench]` for flamegraphs.

### `cimgen` flags

Pass after `--`, e.g. `cargo run -p cimoxide-gen -- --verbose --rule-report`.

| Flag | Default | Effect |
|---|---|---|
| `--schema <glob>` | `CGMES-AP/CGMES/RDFS/61970-600-2_*-AP-Voc-RDFS2020.rdf` | RDF/RDFS schema files |
| `--output <dir>` | `cimmodel/src/generated` | class-table output |
| `--shacl <glob>` | `CGMES-AP/CGMES/SHACL/*.ttl` | SHACL TTL files |
| `--shacl-output <dir>` | `cimvalidation/src` | shape-table output |
| `--python-stubs-output <dir>` | `cimoxide-py/python/cimoxide` | `.pyi` stubs |
| `--verbose` / `-v` | off | parse diagnostics |
| `--skip-report` | off | full skipped-constraint breakdown |
| `--rule-report` | off | the rule-count tables in this README |

`--shacl`, `--shacl-output` and `--python-stubs-output` disable that stage when passed last
with no value.

### Makefile targets

| Target | Effect |
|---|---|
| `make generate` | create output directories, then `cargo run -p cimoxide-gen` |
| `make build` / `make test` | `cargo build` / `cargo test --workspace` |
| `make all` | `generate` + `build` + `test` |
| `make python-dev` / `make python-build` | `maturin develop` / `maturin build --release` in `cimoxide-py` |
| `make clean` | `cargo clean` and remove generated files |

### Codegen stability tests

`cimgen/tests/codegen.rs` regenerates into `target/` and compares hashes:
`cimmodel_codegen_stable`, `nc_classes_codegen_stable`, `cgmes_shapes_codegen_stable`,
`nc_shapes_codegen_stable`. After an intentional schema or generator change:

1. `cargo test -p cimoxide-gen --test codegen -- --nocapture` — the new hash is printed
2. Copy it into the matching `assert_eq!`
3. `cargo run -p cimoxide-gen`
4. Commit hashes and generated files together
