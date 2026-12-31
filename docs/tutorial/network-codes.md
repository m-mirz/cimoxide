# Network Codes

ENTSO-E's Network Code (NC) profiles describe what surrounds a grid model: which outages to study, which
elements to watch, which remedial actions there are. This chapter lists the outages, called contingencies,
of a grid and adds one.

## The model: ReliCapGrid

MicroGrid has no such data. ENTSO-E's [ReliCapGrid](https://github.com/entsoe/relicapgrid) does:

```bash
git clone https://github.com/entsoe/relicapgrid
cd relicapgrid && git checkout f09bb340
```

The commit is the one that the numbers here are from. Here `folder` is the folder `Instance` in it. The example uses the grid of Svedala, one of its regions.

## Read

NC files are read like the others, and together with the grid they belong to:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:read}}
```

The names of NC classes start with `nc:`, as some classes exist in both families. The names of attributes have
no prefix.

The header is a `nc:Dataset`, not a `FullModel`. `conformsTo` says which profile the file has:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:header}}
```

## From a contingency to the grid

A `ContingencyEquipment` says that one piece of equipment fails in one contingency. It refers to both, and
the equipment is in the grid's EQ file:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:follow}}
```

A contingency can have several of them. This query lists the exceptional contingencies with what fails:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:query}}
```

**A query needs the namespaces that the files use.** In NC files `cim:` stands for another namespace than in
CGMES files. In a query `cim:` is always that of CGMES, so the NC one gets a name of its own, here `nccim:`.

## Add a contingency

Which lines are in no contingency?

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:missing}}
```

This adds a contingency for one of them, `L1_ST1-ST4`:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:add}}
```

`CO` is the code of the contingency profile. The file has the contingencies and their header, and nothing of
the grid:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:write}}
```

As in [Write](write.md#give-a-changed-file-a-new-header), a file to pass on needs a new header.

## Validate

NC files are validated with the grid too:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:validate}}
```

- **`All-DanglingReferences`:** the contingencies name their operator, which is in another file.
- **`ContingencyEquipment.Equipment-valueType`:** ENTSO-E's rule lists the equipment classes of other CIM
  versions, not those of CGMES 3.0. It reports correct data, so leave it out.
- **`ActivePowerLimit.normalValue-valueRange`:** a negative limit in the grid.

With the operators' file and without that rule, one dangling reference is left. The header requires another NC
file, which is not among those given:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:complete}}
```

There is no finding for the new contingency:

```python
{{#include ../../crates/cimoxide-py/examples/network_codes.py:added}}
```

The NC rules also give findings of the severity `sh:Info`, such as the number of objects of each class. They
are not mistakes.
