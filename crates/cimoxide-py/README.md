# cimoxide

Read, edit, validate and query power grid models in CGMES and ENTSO-E's Network Code (NC) profiles
from Python. The work is done in Rust: RealGrid, 189,000 objects in 118 MB of RDF/XML, is read in 0.6 s
and validated in 1 s.

```bash
pip install cimoxide
```

The [tutorial](https://m-mirz.github.io/cimoxide/tutorial/start.html) goes through it step by step.

If there is no wheel for your platform, `pip` builds one, which needs a Rust toolchain.

## Read

```python
import cimoxide

ds = cimoxide.decode_files(["model_EQ.xml", "model_SSH.xml", "model_TP.xml", "model_SV.xml"])

len(ds)                           # number of objects
ds.count_type("ACLineSegment")    # number of one class
for line in ds.get_type("ACLineSegment"):
    print(line["id"], line["IdentifiedObject.name"], float(line["ACLineSegment.r"]))
```

An object is a `dict`: `"_type"` is its class, `"id"` its mRID, and the other keys are the attributes
the files have, as `"Class.attr"`. **Values are strings as written**, numbers too. A reference is the
mRID it points to; an attribute given several times is a list. NC classes have a prefix, as in
`"nc:Equipment"`.

## Query

```python
rows = ds.query("""
    SELECT ?name ?r WHERE {
        ?line a cim:ACLineSegment ; cim:IdentifiedObject.name ?name ; cim:ACLineSegment.r ?r .
        FILTER(?r > 1.0)
    }
""")
rows[0]["name"]
```

`query` takes any SPARQL 1.1 query over the CGMES objects; the usual prefixes are known. The first
query builds a graph (2.3 s for RealGrid), which later ones use until the data changes.
`drop_sparql_store()` frees its memory.

## Edit and write

```python
line = ds[mrid]                   # a copy
line["ACLineSegment.r"] = "0.15"
ds[mrid] = line                   # so assign it back

ds["_new"] = {"_type": "BaseVoltage", "id": "_new", "BaseVoltage.nominalVoltage": "110"}
del ds["_new"]

ds.write_xml_files("out/", ["EQ", "SSH", "TP", "SV"])    # out/EQ.xml, ...
```

Each file gets the objects and attributes that belong to its profile, and the header the profile had
when it was read, or else a minimal new one.

## Validate

```python
for v in cimoxide.validate_files(["model_EQ.xml", "model_SSH.xml"], common=True):
    print(v.severity, v.rule_id, v.object_id, v.message)
```

This runs ENTSO-E's SHACL and SPARQL rules on each file and on all of them together. The severity is
`sh:Violation`, `sh:Warning` or `sh:Info`. The profiles are detected from the files' headers; a file
without one is not validated. `quality=True` adds checks that CGMES does not have, `silence=[...]`
leaves out rules.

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
place of the built-in tables. Converting other formats to CGMES is not in the Python package; the
[command line](https://github.com/m-mirz/cimoxide#converting-to-cgmes-30) does it.

## Examples

In [`examples/`](https://github.com/m-mirz/cimoxide/tree/main/crates/cimoxide-py/examples). Without
arguments, each uses a model from the repository's submodule.

- `read.py`, `objects.py`: the code of the tutorial's chapters; they take the folder of MicroGrid
- `query.py`: count objects by class, and find lines with SPARQL
- `edit.py`: change a value, write the profiles and read them again
- `validate.py`: list the findings by rule

The last three take the files of any model. `scripts/bench_realgrid.py` times reading, writing and
validating.

## Development

```bash
git clone --recurse-submodules https://github.com/m-mirz/cimoxide
cd cimoxide && make generate
python3 -m venv .venv && source .venv/bin/activate
pip install maturin pytest
cd crates/cimoxide-py && maturin develop --release && pytest tests/
```
