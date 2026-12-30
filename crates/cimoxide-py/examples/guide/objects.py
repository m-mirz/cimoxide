"""Objects and references: the code of docs/tutorial/objects.md.

    python examples/guide/objects.py [folder]    # default: MicroGrid, from the submodule
"""

import sys
from pathlib import Path

import cimoxide

MICROGRID = "testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase"
folder = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parents[4] / MICROGRID

belgium = sorted((folder / "MicroGrid-BE-MAS").glob("*.xml"))
boundary = sorted((folder / "MicroGrid-BD-MAS").glob("*.xml"))
ds = cimoxide.decode_files(belgium + boundary)

# ANCHOR: object
names = [line["IdentifiedObject.name"] for line in ds.get_type("ACLineSegment")]
assert "BE-Line_1" in names

line = ds["_17086487-56ba-4979-b8de-064025a6b4da"]
assert line["_type"] == "ACLineSegment"
assert line["id"] == "_17086487-56ba-4979-b8de-064025a6b4da"
assert line["IdentifiedObject.name"] == "BE-Line_1"
# ANCHOR_END: object

# ANCHOR: values
assert line["ACLineSegment.r"] == "2.2"
assert float(line["ACLineSegment.r"]) == 2.2

in_service = line["Equipment.inService"] == "true"
assert in_service

end = ds["_3c59d1b0-1ee9-4ca3-9086-4fe102b51b21"]  # a transformer's winding
assert end["PowerTransformerEnd.connectionKind"] == "WindingConnection.Y"
# ANCHOR_END: values

# ANCHOR: absent
load_id = "_cb459405-cc14-4215-a45c-416789205904"
assert ds[load_id]["EnergyConsumer.p"] == "200"

eq_file = "MicroGrid-BE-MAS/20210325T1530Z_1D_BE_EQ_001.xml"
eq_only = cimoxide.decode_file(folder / eq_file)
assert "EnergyConsumer.p" not in eq_only[load_id]
assert eq_only[load_id].get("EnergyConsumer.p") is None
# ANCHOR_END: absent

# ANCHOR: follow
voltage = ds[line["ConductingEquipment.BaseVoltage"]]

assert voltage["_type"] == "BaseVoltage"
assert float(voltage["BaseVoltage.nominalVoltage"]) == 220
# ANCHOR_END: follow

# ANCHOR: back
terminals = [
    terminal
    for terminal in ds.get_type("Terminal")
    if terminal.get("Terminal.ConductingEquipment") == line["id"]
]
assert len(terminals) == 2
# ANCHOR_END: back

# ANCHOR: index
from collections import defaultdict

terminals_of = defaultdict(list)
for terminal in ds.get_type("Terminal"):
    terminals_of[terminal["Terminal.ConductingEquipment"]].append(terminal)

for line in ds.get_type("ACLineSegment"):
    assert len(terminals_of[line["id"]]) == 2
# ANCHOR_END: index

# ANCHOR: subclasses
assert ds.count_type("EnergyConsumer") == 0
assert ds.count_type("ConformLoad") == 3

classes = ["ConformLoad", "NonConformLoad", "EnergyConsumer"]
loads = [load for name in classes for load in ds.get_type(name)]
total = sum(float(load["EnergyConsumer.p"]) for load in loads)
# ANCHOR_END: subclasses
print("total load", total)
