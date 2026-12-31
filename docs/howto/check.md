# Check a model you received

This prints what stands out in a set of files. Give it all files of the model, with the boundary:

```python
{{#include ../../crates/cimoxide-py/examples/check.py:check}}
```

- **Different classes:** two files give the same object classes that do not fit together, so one of them is
  wrong or they do not belong together.
- **Not a CIM class:** misspelt, from another version of CGMES, or an extension. These objects are not
  validated.
- **Many `All-DanglingReferences`:** a file is missing, often the boundary.
- **`cimoxide:File.noHeader`** or **`cimoxide:File.unknownProfile`:** the file does not say which
  profiles it has, so it was not checked. Name them with `profiles=["EQ"]`, or `--profiles EQ` on the command line.
- **Few findings** do not prove that a file is right. The rules of a profile run only on files whose header
  declares it, so look at the headers too.

The script is [`examples/check.py`](https://github.com/m-mirz/cimoxide/blob/main/crates/cimoxide-py/examples/check.py):
`python check.py model/*.xml`. The command line has the same check, `cimox validate --common model/*.xml`.
