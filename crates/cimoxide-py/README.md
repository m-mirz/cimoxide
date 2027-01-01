# cimoxide

Read, edit, validate and query power grid models in CGMES and ENTSO-E's Network Code (NC) profiles
from Python. The work is done in Rust: RealGrid, 189,000 objects in 118 MB of RDF/XML, is read in 0.6 s
and validated in 1 s.

```bash
pip install cimoxide
```

If there is no wheel for your platform, `pip` builds one, which needs a Rust toolchain.

```python
import cimoxide

files = ["model_EQ.xml", "model_SSH.xml", "model_TP.xml", "model_SV.xml"]
ds = cimoxide.decode_files(files)

for line in ds.get_type("ACLineSegment"):                      # objects are dicts, values text
    print(line["id"], line["IdentifiedObject.name"], float(line["ACLineSegment.r"]))

ds.query("SELECT ?name WHERE { ?line a cim:ACLineSegment ; cim:IdentifiedObject.name ?name }")

line = ds[mrid]                                                # a copy
line["ACLineSegment.r"] = "0.15"
ds[mrid] = line                                                # so assign it back
ds.write_xml_files("out/", ["EQ", "SSH", "TP", "SV"])          # out/EQ.xml, ...

for finding in cimoxide.validate_files(files, common=True):    # ENTSO-E's rules
    print(finding.severity, finding.rule_id, finding.object_id, finding.message)
```

## Guide

The [guide](https://m-mirz.github.io/cimoxide/) explains all of this on public models:

- **Tutorial:** [read](https://m-mirz.github.io/cimoxide/tutorial/read.html),
  [objects and references](https://m-mirz.github.io/cimoxide/tutorial/objects.html),
  [query](https://m-mirz.github.io/cimoxide/tutorial/query.html),
  [edit](https://m-mirz.github.io/cimoxide/tutorial/edit.html),
  [write](https://m-mirz.github.io/cimoxide/tutorial/write.html),
  [validate](https://m-mirz.github.io/cimoxide/tutorial/validate.html),
  [Network Codes](https://m-mirz.github.io/cimoxide/tutorial/network-codes.html)
- **How to:** [check a model you received](https://m-mirz.github.io/cimoxide/howto/check.html),
  [get tables for pandas](https://m-mirz.github.io/cimoxide/howto/pandas.html),
  [convert another format to CGMES](https://m-mirz.github.io/cimoxide/howto/convert.html)

Its code is in [`examples/`](https://github.com/m-mirz/cimoxide/tree/main/crates/cimoxide-py/examples),
which the tests run.

## Everything else

| | |
|---|---|
| `decode_file(path)`, `decode_str(text)` | read one file, or text; paths are `str` or `pathlib.Path` everywhere |
| `ds.get(mrid)`, `mrid in ds`, `ds.mrids()`, `for mrid in ds` | look up and list objects |
| `ds.by_type()` | the mRIDs of every class |
| `ds.entries()` | all objects at once; slow for large models |
| `ds.merge(other)` | add another dataset, which is empty afterwards |
| `ds.defined_mrids()` | the objects defined here, not only described |
| `ds.types(mrid)`, `ds.type_conflicts()` | classes that the files give an object |
| `ds.foreign()` | objects of classes that are not in the CIM |
| `ds.to_xml()`, `ds.to_xml_for_profile("EQ")` | RDF/XML as text |

The [docstrings](https://github.com/m-mirz/cimoxide/blob/main/crates/cimoxide-py/python/cimoxide/__init__.pyi)
have the details. For type checkers and completion, `cimoxide.types` has a `TypedDict` for each CGMES
class. It exists for them only: import it under `if TYPE_CHECKING:` and use it with `cast`.

`CIMOXIDE_PROFILES` names directories with ENTSO-E's RDFS and SHACL files, to use in
place of the built-in tables and rules. `validate_files(..., builtin_sparql=True)` keeps the built-in
SPARQL rules, which are faster than the files' queries. Converting other formats to CGMES is not in the Python package; the
command line tool [does it](https://m-mirz.github.io/cimoxide/howto/convert.html).

## Development

```bash
git clone --recurse-submodules https://github.com/m-mirz/cimoxide
cd cimoxide && make generate
python3 -m venv .venv && source .venv/bin/activate
pip install maturin pytest
cd crates/cimoxide-py && maturin develop --release && pytest tests/
```

The tests of two examples need pandas and the submodule `testdata/relicapgrid`, and are skipped without them.
`scripts/bench_realgrid.py` times reading, writing and validating.
