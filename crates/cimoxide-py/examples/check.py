"""Check a model you received: the code of docs/howto/check.md.

    python examples/check.py [xml-files...]    # default: MicroGrid, from the submodule
"""

import sys
from pathlib import Path

MICROGRID = "testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase"
folder = Path(__file__).parents[3] / MICROGRID
files = [Path(arg) for arg in sys.argv[1:]] or [
    *folder.glob("MicroGrid-BE-MAS/*.xml"),
    *folder.glob("MicroGrid-BD-MAS/*.xml"),
]

# ANCHOR: check
from collections import Counter

import cimoxide

ds = cimoxide.decode_files(files)
print(len(ds), "objects")

for mrid, types in ds.type_conflicts():
    print("given different classes:", mrid, types)

for name, count in Counter(o["_type"] for o in ds.foreign().values()).items():
    print("not a CIM class:", name, count)

findings = cimoxide.validate_files(files, common=True)
rules = Counter((f.severity, f.rule_id) for f in findings)
for (severity, rule), count in rules.most_common():
    example = next(f for f in findings if f.rule_id == rule)
    print(f"{count:>6}  {severity:<12}  {rule}")
    print(f"        {example.object_id}: {example.message}")
# ANCHOR_END: check
