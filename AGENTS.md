# AGENTS.md

Guidance for AI coding agents (Claude Code, Codex, Cursor and others) working in this repository.

## What this project does

cimoxide is a Rust workspace for ENTSO-E CGMES and NC (Network Codes) data. It reads the
IEC 61970/61968 RDFS and SHACL schemas, generates class tables that RDF/XML decodes against
and shape tables that one interpreter validates against, and converts and queries the data.

[gridoxide](https://github.com/m-mirz/gridoxide) reads CGMES and converted formats through its
crates, [cimlens](https://github.com/m-mirz/cimlens) runs it in the browser as WebAssembly, and
[eurigrid](https://github.com/m-mirz/eurigrid) converts and validates its cases with `cimox`.

## Commands

```bash
git submodule update --init --recursive   # tests and codegen need the submodules
cargo build
cargo test                                # all crates
cargo test -p cimoxide-gen --test codegen cimmodel_codegen_stable   # one test
cargo bench -p cimoxide-model
cargo run -p cimoxide-gen                 # regenerate cimmodel and cimvalidation
cargo fmt --all && cargo fmt --manifest-path crates/cimoxide-py/Cargo.toml   # CI checks both
```

Formatting is rustfmt's defaults, no `rustfmt.toml`; the generated modules are declared
`#[rustfmt::skip]`.

Submodules: `CGMES-AP/`, `NC-AP/` and `CGMES-AP-2.4.15/` (ENTSO-E's RDFS and SHACL), and in `testdata/`
`CGMES-Test-Configurations/`, `benchmark-grids/` (for `cimimport`'s tests; the commit gridoxide
pins) and `relicapgrid/` (for `scripts/relicapgrid` and an example of the Python package), which only
`git submodule update --init --checkout testdata/relicapgrid` fetches.

## Crates

Data flow: RDFS/SHACL → `cimgen` → `cimmodel` (class tables) + `cimvalidation` (shape tables).

| Directory / `use` | crates.io package | Role |
|---|---|---|
| `crates/cimgen/` | `cimoxide-gen` (binary `cimgen`) | code generator |
| `crates/cimschema/` | `cimoxide-schema` | RDFS and SHACL parser, shared by `cimgen` and the runtime loaders |
| `crates/cimmodel/` | `cimoxide-model` | class tables, decoder, RDF/XML and JSON conversion |
| `crates/cimvalidation/` | `cimoxide-validation` | shape-table interpreter plus hand-written rules |
| `crates/cimsparql/` | `cimoxide-sparql` | SPARQL 1.1 over an in-memory oxigraph store |
| `crates/cimimport/` | `cimoxide-import` | other grid formats, and CGMES 2.4.15, into CGMES 3.0 |
| `crates/cimview/` | `cimoxide-view` | a model set's grid, diagrams and tree as JSON, and text edits across its files |
| `crates/cimoxide/` | `cimoxide` | facade re-exporting the libraries |
| `crates/cimoxide-cli/` | `cimoxide-cli` (binary `cimox`) | CLI |
| `crates/cimoxide-lsp/` | `cimoxide-lsp` (binary `cimlsp`) | language server; VS Code extension in `editors/vscode/` |
| `crates/cimoxide-mcp/` | `cimoxide-mcp` (binary `cimmcp`) | MCP server for chat clients; bundled by the extension |
| `crates/cimoxide-py/` | — | PyO3 bindings, outside the workspace |

`cargo -p` takes the package name. **Each module's header comment says what it does and why:** read it
first, and keep it right. Below is only what spans modules, or goes wrong without anyone noticing.

Generated, not to be edited by hand: `crates/cimmodel/src/generated/` and
`crates/cimvalidation/src/{cgmes,cgmes_2_4_15,nc}_{shapes,profiles}.rs`.

### `cimmodel`

- **There are no generated types.** Every object is an `Element`: its class, its mRID and its fields
  as written (`Class.attr` → `FieldValue`, unparsed). Undeclared attributes and values that do not
  parse are kept.
- Everything known about a family of profiles is its `Schema`, read through
  `registry::type_registry()`.
- **Merging files:** a later scalar wins, reference lists join. An object typed differently by
  different files keeps every type and is filed under the most specific one.
- **Objects of unknown classes** are in `CimDataset::foreign`, apart from `entries`: validation,
  SPARQL and lookups never see them, the XML of the whole dataset has them, and
  `CimDataset::unknown_classes` counts them. A difference model's blocks are in
  `CimDataset::differences`, never in `entries`.
- **How a field was written** (namespaces, `rdf:datatype`, prefixes) is kept beside the values for the
  XML encoder; JSON carries none of it, and cannot say whether a string is a reference.
- **`phases.rs`** has standard CIM classes for unbalanced grids that no CGMES profile has, written in
  Rust: profile code `PH`, a file of its own that adds to EQ and SSH, in CGMES's units. A class goes
  there only if an importer fills it and a program reads it.
- **Performance:** field keys are `&'static str` (`base::intern` for undeclared ones); do not bring
  back `String` keys. `FastMap`'s hasher has a fixed seed, so that orders are reproducible. Core
  crates take no dependency for it, nor one that is in `Cargo.lock` only through oxigraph.

### Profile families

CGMES and NC share 164 class names and both use the prefix `cim`, so **only the namespace tells them
apart** (`http://iec.ch/TC57/CIM100#` and `https://cim.ucaiug.io/ns#`). `Family` in
`crates/cimschema/src/family.rs` holds what differs.

- NC class names and `by_type` keys carry an `nc:` prefix.
- Import the two into **separate** `CimSpecification`s: they bind the same prefixes differently.
- CGMES profiles: `EQ OP DY SV SSH SC GL DL EQBD`, and our `PH`.
- Tables come from the generated code or, with the features `dynamic-schema` and `dynamic-shapes`,
  from ENTSO-E's files (`CIMOXIDE_PROFILES`). A file's family and role come from what it declares,
  never from its name or directory.
- **Versions of CGMES** (`registry::VERSIONS`: 3.0 and 2.4.15) have the same bare class names and a
  registry each, with NC's classes in both. A model has one version, by its namespace. Take the classes from
  `CimDataset::registry()`, `cimview`'s `Index::registry()` or `registry::registry_of(class)`;
  `type_registry()` is 3.0's, for code that makes a model. What is cached by version goes into `PerVersion`.
- 2.4.15's tables are behind the feature `cgmes-2-4`, on in the programs, the Python package and the
  facade. Its rules are all for one file, and its one query is in `sparql/cgmes24.rs`. The importer reads it
  with `decode_str_as_cgmes_3`.
- `cimschema`'s `postprocess` is mandatory for both ways. The class tables have two code paths, which
  `crates/cimmodel/tests/dynamic_schema.rs` holds together.

### Shape tables (`cimvalidation`)

Both families validate through `bag.rs` over a shape table. Which shapes run follows from the profiles
in the files' headers; on a file that declares no known profile those of the profiles the user names run,
else none, and a finding says so. To preserve:

- A concrete `sh:targetClass` matches that class only, an abstract one its concrete descendants.
  Widening concrete targets gives some 14,000 false findings.
- `sh:closed` on an abstract class governs its descendants, except those below a class with a closed
  shape of its own in the same file.
- `sh:class` holds if any type of a merged element fits. Where the file lacks the object referred to,
  NC shapes look in the other files, CGMES shapes stay silent: their lists hold only their own
  profile's classes, and would fail 31,000 times on the test configurations.
- `sh:minCount` on `IdentifiedObject.mRID` skips a CGMES object that is only described
  (`rdf:about`): the EQ file writes its mRID.
- Paths are **not** checked against the class table. A path through an absent element is silent.
- A finding is reported once for each element and rule. `sh:Info` does not count for `cimox
  validate`'s exit code; tests that want a clean NC dataset filter it, as `ClassCount` is on every
  class.
- **Loaded files and `Config::strict` mean the rules as written** (`as_written`): none of the exceptions above for the set,
  the mRID and one finding for each element hold, so that the results are those of other SHACL engines.
  cim-bench's expected reports for ReliCapGrid are the reference.
- Resolve when the table is built, never for each element.
- **Threads go through `par.rs`,** in runs joined in order, so that the output is that of one thread.
  Small fixtures do not split: compare `cimox`'s output on real data. On wasm32-unknown-unknown
  `std::thread` compiles and panics; `cimoxide-model` and `cimoxide-validation` must run there.

### Hand-written rules (`crates/cimvalidation/src/sparql/`)

ENTSO-E's `sh:sparql` rules in Rust, read through `sparql::Fields`, whose key is the declaring class
(`Equipment.inService` on a Breaker). `sparql_shapes` runs the queries as written, which
`validate_files` does instead of these rules where the shapes came from files: then only our own still
run. Shapes the table has no form for run as queries as well (`cimschema::shacl::as_query`).
`tests/sparql_shapes.rs` lists every difference with its reason (`KNOWN`): a change that moves one
updates that table. With `Config::strict` the rules in `strict.rs` stand in for those, and the test
allows no difference, in number either: a query that differs from its rule needs an entry in both.

- **An absent value is not a value.** Never default a missing number to 0; compare an `OPTIONAL` one
  only when given. A flag is `== Some(true)`.
- Where the SPARQL cannot report (a misspelt property, bindings that contradict), implement its
  `sh:description` and say so at the rule.
- Do not write by hand what the shape table runs already.
- A rule that reads another profile's attributes runs on the merged dataset (`across_groups`): for a
  file by itself it never fires, or wrongly. So do the `*SolvedMAS` rules.
- `Fields::of_class` and `get` match the exact class; through a reference use `Fields::of`.
- `tests/sparql_presence.rs` tests each rule with values present, absent and zero.

**Checking a change:** compare `cimox validate --common --quality --format json` before and after, as
multisets of `(object_id, rule_id, property)`, over the CGMES test configurations and on copies changed
to trigger the rules touched. Time with alternating runs in one session: identical code has drifted by
20% between sessions.

### `cimimport`

A module for each format, whose `parse` reads and whose `map` builds; `grid`, `dc`, `windings` and
`build` are shared.

- What an importer assumes or leaves out is in its notes. What the source has and CGMES cannot hold is
  source data too, under the source's own names, noted and kept in one call (`Map::lose`,
  `Report::lose`, `leave_out`). What is converted is not kept a second time.
- mRIDs stay the same when a file is converted again.
- A new format, or an extension that adds to a file, also goes into the extension's `src/convert.ts`
  and `package.json`.

### `cimoxide-lsp`, `cimview` and the VS Code extension

- **A model set** is every CIM XML file in a directory, or the files the user chose. An open buffer
  goes before the disk.
- Diagnostics must stay equal to `cimox validate --format json` for a directory, as sets of
  `(object_id, rule_id, property)`; so must `cimmcp`'s (`tests/protocol.rs`).
- **VS Code hands no file over 50 MB to an extension.** The server sees neither its opening nor its
  saving, and the editor's quick fixes and rename do not work in it. Hence the model tree has its own,
  from the files on disk, and the extension saves every edit of the server's.
- The decoder keeps no positions: `cimview::index` makes a pass of its own.
- `cimview` also runs in cimlens, as WebAssembly: no threads, no clock, no random numbers of its own.
  It draws nothing and does not know where an object is written; its caller says (`Locations`).
- Views are built with the grid, from the datasets validation consumes afterwards. What is costly
  (`overview`) is made only when asked for.
- Moving something in a diagram changes the points of its diagram objects alone, so that a diagram made
  elsewhere keeps its ids and names.
- A webview loads nothing from the network: esbuild bundles what it needs into `dist/`.
- `npm test` in `editors/vscode/` runs the extension in a downloaded VS Code; it needs
  `server/cimlsp`, and `xvfb-run` without a display. `npm run screenshots` takes the README's.

### `cimoxide-mcp`

Tools read; only `convert`, `export` and `edit` write, inside the workspace, never over a file unless
told to, and never over a model set's own files. Edits are applied to a fresh decode and never live in
the session.

## Codegen stability tests

`crates/cimgen/tests/codegen.rs` hashes the generated output. After an intentional change of the
generator or a schema:

1. Run the tests; the failure message shows the new hash
2. Update the `assert_eq!` hashes
3. Regenerate with `cargo run -p cimoxide-gen`
4. Commit the hashes; the generated files are ignored by git

## Releasing

The version lives once in the root `Cargo.toml` (`[workspace.package]`, `[workspace.dependencies]`),
and by hand in `crates/cimoxide-py/` (`Cargo.toml`, `pyproject.toml`) and `editors/vscode/package.json`,
whose workflow fails when they differ. Pushing a `v*` tag publishes the binaries, the crates, the
Python packages and the extension. A stalled run of `crates-io.yml` can be run again as it is:
`scripts/publish-workspace.sh` skips what is out already.

## Where explanations go

Each kind of explanation has one place:

| What | Where |
|---|---|
| What changed: the bug found, what was wrong before, what was tried, how the work went | The commit message or pull request description |
| Why the code does something in a certain way | A comment in the code, next to it |
| How to use it | `README.md`, short |
| Step by step, for users: the tutorial | `docs/tutorial/`; its code is in `crates/cimoxide-py/examples/`, which the Python tests run |
| Reference: what validation covers, how data becomes RDF, export | `docs/` |

`docs/` is also the site, built with mdBook (`mdbook serve docs`). mdBook does not fail on a missing include or
a dead link: `python3 scripts/check_docs.py` does, in CI too.

The docs and the code comments describe how things are now. Leave out phrases like "used to", "no
longer", "this was a bug", "an earlier version", "now fixed" and "found while building". When a bug
taught something that still holds, state that as a property of the method and leave the
story to the commit message.

## Example grids

Keep example files in this repository few and small: most example grids belong in
`testdata/benchmark-grids`, with their origin and licence in its `PROVENANCE.md`. A file whose licence does
not allow that is for comparing locally and is not committed anywhere.

## Commits and pull requests

- Sign commits off (`git commit -s`), and add no attribution lines for tools.
- Descriptions are short, plain prose: the problem, the change, how it was checked. No headings or
  lists, lines of at most 72 characters.
- Commit, push and open pull requests only when asked to.
