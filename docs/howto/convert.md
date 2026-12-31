# Convert another format to CGMES

The command line tool `cimox` converts grids from MATPOWER, UCTE-DEF, PSS/E, PowerFactory, PowSyBl,
pandapower and CGMES 2.4.15 to CGMES 3.0. The
[README](https://github.com/m-mirz/cimoxide#converting-to-cgmes-30) lists the file types. The Python package
does not convert, but reads the result.

## Install `cimox`

Take the binary for Linux or Windows from the
[latest release](https://github.com/m-mirz/cimoxide/releases/latest), or build it with
`cargo install cimoxide-cli`.

## Convert

With [`case14.m`](https://github.com/m-mirz/benchmark-grids/blob/main/matpower/case14.m), a MATPOWER case with
14 buses:

```bash
cimox convert case14.m --out model/
```

This writes a file for each profile, `case14_EQ.xml`, `case14_SSH.xml`, `case14_TP.xml` and `case14_SV.xml`.

**Read the notes that it prints.** They say what was assumed and what was left out:

```text
case14.m: note: 14 bus(es) without a base voltage (baseKV 0) given 1 kV; their per-unit values are kept
case14.m: note: 14 buses in 11 substations, grouped by transformer
case14.m: note: mpc.gencost not converted
```

What CGMES has no place for, here the generators' costs, is in `case14.source.json`, by the id of the object
it belongs to.

Converting the same file again gives the objects the same ids.

## Use the result

```python
from pathlib import Path

import cimoxide

files = sorted(Path("model").glob("*.xml"))
ds = cimoxide.decode_files(files)
assert ds.count_type("ACLineSegment") == 17
assert ds.count_type("PowerTransformer") == 3
```

[Validate](../tutorial/validate.md) the files before you pass them on. A source rarely has everything that
CGMES asks for, so expect findings.
