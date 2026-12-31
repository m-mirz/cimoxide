# cimoxide

cimoxide reads, edits, validates and queries power grid models in CGMES and in ENTSO-E's Network Code
(NC) profiles. The work is done in Rust. You can use it from Python, on the command line, in VS Code
and from Rust.

- **[Tutorial](tutorial/start.md):** the Python package step by step, on a small public model.
- **How to:** [check a model you received](howto/check.md), [get tables for pandas](howto/pandas.md),
  [convert another format to CGMES](howto/convert.md).
- **Reference:** how [data](data.md) is read, queried and written, and what [validation](validation.md)
  covers.
- **Python API:** every function is described in the
  [type stub](https://github.com/m-mirz/cimoxide/blob/main/crates/cimoxide-py/python/cimoxide/__init__.pyi),
  which your editor shows too.
- **Everything else:** the [README](https://github.com/m-mirz/cimoxide#readme) lists the command line
  tool, the editor extension, the Rust crates and the servers.

These pages describe the `main` branch, which can be ahead of the last release.
