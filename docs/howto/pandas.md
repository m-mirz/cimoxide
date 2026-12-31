# Get tables for pandas

The objects of a class are a list of `dict`, which [pandas](https://pandas.pydata.org/) takes as it is. Each
object is a row, and each attribute a column:

```python
{{#include ../../crates/cimoxide-py/examples/tables.py:table}}
```

An attribute that an object does not have is `NaN` in its row.

## Numbers

All values are text. Convert the columns to calculate with:

```python
{{#include ../../crates/cimoxide-py/examples/tables.py:numbers}}
```

## Follow a reference

A reference is the id of another object, so it can be looked up in that class's table:

```python
{{#include ../../crates/cimoxide-py/examples/tables.py:join}}
```

## Over several classes

When a table needs many classes, a [query](../tutorial/query.md) is shorter. Its result is a list of `dict`
too:

```python
{{#include ../../crates/cimoxide-py/examples/tables.py:query}}
```

## Write changes back

The table is a copy. Put the changed values into the objects, as text:

```python
{{#include ../../crates/cimoxide-py/examples/tables.py:back}}
```

The script is [`examples/tables.py`](https://github.com/m-mirz/cimoxide/blob/main/crates/cimoxide-py/examples/tables.py).
