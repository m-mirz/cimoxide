# Read a model

## Read files

A CGMES model comes in several files, usually one for each **profile**: equipment (EQ), steady state
hypothesis (SSH), topology (TP), state variables (SV) and others. `decode_files` reads them into one
**dataset**:

```python
{{#include ../../crates/cimoxide-py/examples/guide/read.py:read}}
```

The files describe the same objects. A line's resistance is in the EQ file and whether it is in service
in the SSH file; in the dataset it is one object with both.

Where two files give different values for the same attribute, the later file wins.

## Do not forget the boundary

The Belgian files refer to objects that are in the boundary's file, such as the base voltages that both
countries use. Without that file, such a reference leads nowhere:

```python
{{#include ../../crates/cimoxide-py/examples/guide/read.py:boundary}}
```

## See what is in it

`count_type` counts the objects of one class. `by_type` gives the ids of all objects by class:

```python
{{#include ../../crates/cimoxide-py/examples/guide/read.py:classes}}
```

## Look at the headers

Each file has a header, an object of the class `FullModel`. It says which profiles the file has, for which
time, and which version it is:

```python
{{#include ../../crates/cimoxide-py/examples/guide/read.py:headers}}
```

The EQ file declares two profiles, as it has the data for short-circuit calculations (SC) too.
`Model.profile` is then a list, and text in the other headers.

## When a file cannot be read

A file that is missing, cut off or not XML is a `RuntimeError`, which names the file:

```python
{{#include ../../crates/cimoxide-py/examples/guide/read.py:errors}}
```

A file with wrong *content* is read, whatever it says: classes and attributes that CGMES does not have
are kept, and so are values that are not valid. Finding them is what validation is for.
