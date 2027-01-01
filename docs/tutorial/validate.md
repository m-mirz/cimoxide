# Validate

ENTSO-E publishes the rules for its profiles: which attributes are mandatory, which values are allowed, and
what has to fit together. cimoxide has these rules built in.

## Validate files

`validate_files` takes the files, not a dataset, as many rules are about a single file:

```python
{{#include ../../crates/cimoxide-py/examples/validate.py:validate}}
```

The files' headers decide which rules apply. The rules of a profile run only on a file whose header declares
it. A file without a header is not checked, and the finding `cimoxide:File.noHeader` says so. To check it,
name its profiles, for example `profiles=["EQ"]`. The same holds for a header that names no profile cimoxide
knows, with the finding `cimoxide:File.unknownProfile`.

To validate files more than once, or to query them too, read them with `ModelSet`, which keeps them
apart: `model = cimoxide.ModelSet(files)`, then `model.validate()` with the same options, and
`model.dataset()` for the merged dataset.

With `common=True`, the rules that hold for all profiles together run too:

```python
{{#include ../../crates/cimoxide-py/examples/validate.py:common}}
```

ENTSO-E's own test model has two findings. The first is a mistake in the boundary: the line with the id
`_54a2e470-ef70-443f-ae81-bcf2d117caa3` has an mRID that ends in `caa2`, which belongs to another line. A
finding is a reason to look, whoever made the file.

## Include the boundary

Without the boundary, 50 references lead nowhere:

```python
{{#include ../../crates/cimoxide-py/examples/validate.py:boundary}}
```

## Find a mistake

To check what you changed, write it to a folder, here `out`, and validate the files. A negative resistance is a number, but not one
that a line can have:

```python
{{#include ../../crates/cimoxide-py/examples/validate.py:mistake}}
```

| Attribute of a finding | |
|---|---|
| `object_id`, `class_` | the object and its class |
| `property` | the attribute, empty if the rule is not about one |
| `message`, `description` | what is wrong, and more about the rule |
| `rule_id`, `name` | the rule |
| `severity` | `sh:Violation`, `sh:Warning` or `sh:Info` |

## Leave out rules

`silence` leaves out rules by their id, for findings that you know:

```python
{{#include ../../crates/cimoxide-py/examples/validate.py:silence}}
```

## More checks

`quality=True` adds checks that CGMES does not ask for but that often point to a mistake:

```python
{{#include ../../crates/cimoxide-py/examples/validate.py:quality}}
```

[Validation](../validation.md) lists them, and what is covered of ENTSO-E's rules.
