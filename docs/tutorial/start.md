# Before you start

## Install

```bash
pip install cimoxide
```

The package needs Python 3.9 or later. The tutorial needs a cimoxide later than 0.10.0, which takes
paths as text only; until that is released,
[build it from the repository](https://github.com/m-mirz/cimoxide/tree/main/crates/cimoxide-py#development).

## The model: MicroGrid

ENTSO-E publishes MicroGrid, a small CGMES 3.0 model, to test software. It has a part of Belgium, a part
of the Netherlands, and the boundary between them. The tutorial uses Belgium and the boundary.

Get it with git:

```bash
git clone https://github.com/m-mirz/CGMES-Test-Configurations
```

or as a [zip file from ENTSO-E](https://www.entsoe.eu/Documents/CIM_documents/Grid_Model_CIM/CGMES_ConformityAssessmentScheme_TestConfigurations_v3-0-3.zip).

The examples call the folder `v3.0/MicroGrid/MicroGid-BaseCase` in it `folder`. The missing *r* is part of
its name.

| In `folder` | Content |
|---|---|
| `MicroGrid-BE-MAS` | Belgium |
| `MicroGrid-NL-MAS` | the Netherlands |
| `MicroGrid-BD-MAS` | the boundary |

## How to read the examples

- **An `assert` shows a result.** `assert len(ds) == 556` says that the dataset has 556 objects. Your own
  code does not need these lines.
- **`ds` is the dataset** of the first chapter: Belgium with the boundary.
- **Each chapter is a script** in
  [`examples/guide/`](https://github.com/m-mirz/cimoxide/tree/main/crates/cimoxide-py/examples/guide).
  Give it your `folder` to run it: `python read.py .../MicroGid-BaseCase`. The scripts run with
  cimoxide's tests, so what you see here works.
