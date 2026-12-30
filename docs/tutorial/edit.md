# Edit

`ds` is the dataset of [the first chapter](read.md): Belgium with the boundary. Editing changes the dataset
only, never the files; [writing](write.md) is the next chapter.

## Change a value

An object from the dataset is a copy. Change it, then assign it back:

```python
{{#include ../../crates/cimoxide-py/examples/edit.py:change}}
```

Values are text, numbers too. A number that is not text is a `ValueError`.

The same for all objects of a class:

```python
{{#include ../../crates/cimoxide-py/examples/edit.py:many}}
```

## Remove a value

```python
{{#include ../../crates/cimoxide-py/examples/edit.py:remove}}
```

## Add an object

A new object needs `"_type"`, its class, and `"id"`. The id has to be new, and is `_` and the mRID by custom:

```python
{{#include ../../crates/cimoxide-py/examples/edit.py:add}}
```

A reference to another object is the other object's id, as in the objects you read.

## Delete an object

```python
{{#include ../../crates/cimoxide-py/examples/edit.py:delete}}
```

This deletes the one object. What refers to it stays, here the two terminals of the line, and then refers to
nothing. Delete or change these objects too.

## What is checked

A class that CIM does not have is an error:

```python
{{#include ../../crates/cimoxide-py/examples/edit.py:errors}}
```

Nothing else about the content is checked here, neither the names of attributes nor their values. A misspelt
attribute is kept like any other. [Validate](validate.md) what you have written.
