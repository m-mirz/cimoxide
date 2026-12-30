# Write

## Write the files

`write_xml_files` writes a file for each profile you name into a folder, here `out`:

```python
{{#include ../../crates/cimoxide-py/examples/write.py:write}}
```

Each file gets the objects and attributes that belong to its profile. `out` is created if it does not exist,
and files of the same name in it are replaced.

- **Read without the boundary what you want to write.** The dataset does not know which file an object came
  from, so the boundary's objects would be written into the Belgian EQ file.
- **Name every profile the model has.** What belongs to none of them is not written, and there is no message.
- **A file with two profiles needs only one name.** The header of the Belgian EQ file declares EQ and SC, and
  `EQ.xml` has the data of both. With `"SC"` in the list, the same file would be written twice.

What was written can be read again, with the same content:

```python
{{#include ../../crates/cimoxide-py/examples/write.py:again}}
```

To get one file as text instead:

```python
{{#include ../../crates/cimoxide-py/examples/write.py:text}}
```

## Give a changed file a new header

The files have the headers they had when they were read. The EQ file, though changed, still has the id of the
original. Before you send it to somebody, give it a new one:

```python
{{#include ../../crates/cimoxide-py/examples/write.py:header}}
```

The header is an object like any other, and the file's id is the object's id. `Model.Supersedes` says which
file the new one replaces.

The other files' headers name the EQ file they belong to in `Model.DependentOn`. They need the new id, and
then new headers of their own.

A profile without a header in the dataset gets a minimal one, for you to complete.
