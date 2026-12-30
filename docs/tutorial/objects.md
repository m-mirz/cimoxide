# Objects and references

`ds` is the dataset of the [last chapter](read.md): Belgium with the boundary.

## An object is a `dict`

`get_type` gives all objects of a class. With its id, an object is found directly:

```python
{{#include ../../crates/cimoxide-py/examples/guide/objects.py:object}}
```

- `"_type"` is the class and `"id"` the id, as the file writes it.
- All other keys are attributes, named as in CIM: the class that declares the attribute, a point, and its
  name. The name of a line is `IdentifiedObject.name`, as every named object has one.

The `dict` is a copy. Changing it does not change the dataset.

## Values are text

Values are given as the file writes them. Convert them where you need a number or a truth value:

```python
{{#include ../../crates/cimoxide-py/examples/guide/objects.py:values}}
```

## Absent values

An object has only the keys that the files give. Many attributes are optional, and others are in a file
that you may not have read. The power of a load is in the SSH file:

```python
{{#include ../../crates/cimoxide-py/examples/guide/objects.py:absent}}
```

So use `.get` for what may be missing, and do not take a missing value for zero.

## Follow a reference

A reference is the id of another object. Look it up in the dataset:

```python
{{#include ../../crates/cimoxide-py/examples/guide/objects.py:follow}}
```

`ds[id]` raises a `KeyError` if there is no such object, and `ds.get(id)` gives `None`.

## Follow it backwards

CGMES writes a reference at one of its two ends only. A terminal names its line, but the line does not
name its terminals. To go from the line to them, look through the terminals:

```python
{{#include ../../crates/cimoxide-py/examples/guide/objects.py:back}}
```

If you do this for many objects, go through the terminals once and keep the result:

```python
{{#include ../../crates/cimoxide-py/examples/guide/objects.py:index}}
```

## A class does not include its subclasses

`get_type` and `count_type` take the exact class. MicroGrid's loads are of the class `ConformLoad`, a
subclass of `EnergyConsumer`, so asking for `EnergyConsumer` finds nothing:

```python
{{#include ../../crates/cimoxide-py/examples/guide/objects.py:subclasses}}
```

The attributes keep the name of the class that declares them, `EnergyConsumer.p`.
