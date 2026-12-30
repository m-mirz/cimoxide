# Query with SPARQL

[SPARQL](https://www.w3.org/TR/sparql11-query/) is the query language for the kind of data that CGMES is.
It is worth its effort when a question follows references through several classes.

`ds` is the dataset of [the first chapter](read.md): Belgium with the boundary.

## Find objects by their values

A query describes the objects to find. This one finds the lines with a resistance above 2 ohm:

```python
{{#include ../../crates/cimoxide-py/examples/query.py:select}}
```

- `a cim:ACLineSegment` asks for the class, exactly this one as in `get_type`.
- The attributes have their usual names with `cim:` before them. The prefixes `cim:`, `eu:`, `md:`, `dm:`,
  `rdf:` and `xsd:` are known without declaring them.
- Each result is a `dict` with the variables after `SELECT`. The values are text, but the query itself
  compares numbers as numbers.

## Follow references

A slash goes through a reference. From the line to its base voltage, and there to the voltage:

```python
{{#include ../../crates/cimoxide-py/examples/query.py:path}}
```

## Combine files

The query sees all files as one graph. The power of a load is in the SSH file, how it is connected in EQ and
TP, and the calculated voltage in SV:

```python
{{#include ../../crates/cimoxide-py/examples/query.py:join}}
```

This also goes against the direction of a reference: the terminal names the load, and the query starts from
the load.

## Calculate

```python
{{#include ../../crates/cimoxide-py/examples/query.py:total}}
```

This adds up all loads of whatever class, as it asks for the attribute only.

## Yes or no

`ASK` gives `True` or `False`:

```python
{{#include ../../crates/cimoxide-py/examples/query.py:ask}}
```

## From a result back to the object

In a query, an object is identified by `urn:uuid:` and its mRID, while the files and the dataset write `_`
before the mRID. The class is in the query because the line's symbol in the diagram has the same name:

```python
{{#include ../../crates/cimoxide-py/examples/query.py:object}}
```

## Good to know

- **The first query is slower than the others,** as it builds the graph. The graph is kept until the dataset
  is changed. `ds.drop_sparql_store()` frees its memory.
- **An `OPTIONAL` value that is absent** has no key in the result.
- **A mistake in the query** is a `RuntimeError` that says where it is. A misspelt attribute is not a mistake
  for SPARQL: the query finds nothing.
