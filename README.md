# cimoxide

Rust tooling for power grid models in [CGMES](https://www.entsoe.eu/data/cim/cim-for-grid-models-exchange/)
and ENTSO-E's Network Code (NC) profiles: reading and writing RDF/XML, SHACL validation, SPARQL
queries, and conversion from other grid formats. The class and shape tables are generated from
ENTSO-E's own files.

| Use it | Install | More |
|---|---|---|
| on the command line, `cimox` | `cargo install cimoxide-cli` | [below](#command-line) |
| in VS Code | [Marketplace](https://marketplace.visualstudio.com/items?itemName=m-mirz.cimoxide) | [README](editors/vscode/README.md) |
| from Python | `pip install cimoxide` | [README](crates/cimoxide-py/README.md) |
| from Rust | `cargo add cimoxide` | [below](#rust) |
| in an LLM chat, `cimmcp` (MCP) | `uvx --from cimoxide-mcp cimmcp` (Linux x86_64) | [README](crates/cimoxide-mcp/README.md) |
| in another editor, `cimlsp` (LSP) | `cargo install cimoxide-lsp` | [options](crates/cimoxide-lsp/src/main.rs) |

The [guide](https://m-mirz.github.io/cimoxide/) has a tutorial for the Python package.

Each [release](https://github.com/m-mirz/cimoxide/releases) has `cimox` as a binary for Linux and
Windows; on macOS, install it with `cargo`.

## Command line

```bash
cimox import model/*.xml                          # decode and count the elements
cimox validate model/*.xml                        # SHACL and SPARQL rules
cimox query --query "SELECT ..." model/*.xml      # SPARQL 1.1 over the merged files
cimox convert case.m --out model/                 # another format to CGMES 3.0
cimox convert --to json model/*.xml --out m.json  # RDF/XML to JSON, and back with --to xml
```

Run `cimox` without arguments for all options.

### Converting to CGMES 3.0

| Format | Files |
|---|---|
| MATPOWER | `.m` |
| UCTE-DEF | `.uct` |
| PSS/E | `.raw` (versions 32, 33, 35), `.rawx`, with `.seq` and `.dyr` |
| PowerFactory | `.dgs` |
| PowSyBl IIDM | `.xiidm`, `.jiidm` |
| pandapower | `.json`, from its `to_json` |
| CGMES 2.4.15 | the `.xml` files of a model set, boundary included |

The result is one file for each profile the source has data for. Assumptions and omissions are
printed as notes. What CGMES has no place for, such as generator costs, goes to
`<name>.source.json`, by mRID. Loads and generators given phase by phase go to `_PH.xml`, a profile of
our own with standard CIM classes.

### Validating

The profiles are detected from the files' headers. A file that declares none is reported and not
checked, unless `--profiles` says which rules to run on it.

| Flag | Effect |
|---|---|
| `--profiles EQ,SSH,...` | check only these of the detected profiles, and files that declare none for all of these |
| `--solved` / `--not-solved` | force the rules for solved or unsolved models |
| `--common` | add the common checks across profiles |
| `--quality` | add 14 [quality checks](docs/validation.md#cimdesk-quality-checks---quality) that CGMES does not have |
| `--strict` | report what ENTSO-E's rules give [as written](docs/validation.md#the-built-in-rules-as-written---strict), known mistakes included |
| `--silence rule1,rule2` | leave out rules by id |
| `--format text\|json\|sarif` | output format; `sarif` is for code-scanning tools |

With `text`, the exit status is 2 if there is a violation or a warning; with `json` and `sarif` it is
always 0. [docs/validation.md](docs/validation.md) has the coverage by profile, what is skipped, and
defects in the published SHACL files.

### Other profile versions

`CIMOXIDE_PROFILES` names directories with ENTSO-E's RDFS and SHACL files, to use in place of the
built-in tables and rules, SPARQL rules included. `cimox`, the servers and the Python package all
read it:

```bash
CIMOXIDE_PROFILES=CGMES-AP:NC-AP cimox validate model/*.xml
```

With ENTSO-E's [profiles for CGMES 2.4.15](https://github.com/entsoe/application-profiles-library/tree/cgmes-v2-4)
it validates and queries 2.4.15 models as what they are, not converted:

```bash
CIMOXIDE_PROFILES=CGMES-AP-2.4.15 cimox validate model_2.4.15/*.xml
```

## Rust

Every object is an `Element`: its class, its mRID and its fields as written. There are no generated
types, and nothing in a file is dropped for being unknown.

```rust
use cimoxide::model::CimDataset;

let ds = CimDataset::decode_file(Path::new("model_EQ.xml"))?;
for mrid in &ds.by_type["ACLineSegment"] {
    let line = &ds.entries[mrid];
    println!("{:?} {:?}", line.get_str("IdentifiedObject.name"), line.get_f64("ACLineSegment.r"));
}
```

CGMES and NC share many class names, so NC's carry a prefix: `ds.by_type["nc:Equipment"]`.
[docs/data.md](docs/data.md) covers loading schemas at runtime, SPARQL and RDF/XML export.

| Crate | Role |
|---|---|
| `cimoxide` | all of the libraries below in one |
| `cimoxide-model` | data model, decoder, RDF/XML and JSON |
| `cimoxide-validation` | validation |
| `cimoxide-sparql` | SPARQL |
| `cimoxide-import` | conversion from other formats |
| `cimoxide-view` | a model's grid, diagrams and object tree as JSON, for drawing |

On RealGrid, with 189,000 elements, `cimox import` takes 0.8 s and `cimox validate` 1.4 s.

## Development

```bash
git clone --recurse-submodules https://github.com/m-mirz/cimoxide
make generate      # class and shape tables, from ENTSO-E's files
make test
```

[AGENTS.md](AGENTS.md) describes the crates and what to watch out for when changing them.
