"""Edit: the code of docs/tutorial/edit.md.

    python examples/edit.py [folder]    # default: MicroGrid, from the submodule
"""

import sys
from pathlib import Path

import cimoxide

MICROGRID = "testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase"
folder = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parents[3] / MICROGRID

belgium = sorted((folder / "MicroGrid-BE-MAS").glob("*.xml"))
boundary = sorted((folder / "MicroGrid-BD-MAS").glob("*.xml"))
ds = cimoxide.decode_files(belgium + boundary)

# ANCHOR: change
line_id = "_17086487-56ba-4979-b8de-064025a6b4da"

line = ds[line_id]
line["ACLineSegment.r"] = "2.5"
assert ds[line_id]["ACLineSegment.r"] == "2.2"  # not yet

ds[line_id] = line
assert ds[line_id]["ACLineSegment.r"] == "2.5"
# ANCHOR_END: change

# ANCHOR: many
for line in ds.get_type("ACLineSegment"):
    line["ACLineSegment.r"] = str(float(line["ACLineSegment.r"]) * 1.1)
    ds[line["id"]] = line
# ANCHOR_END: many

# ANCHOR: remove
line = ds[line_id]
del line["IdentifiedObject.description"]
ds[line_id] = line
assert "IdentifiedObject.description" not in ds[line_id]
# ANCHOR_END: remove

# ANCHOR: add
import uuid

mrid = str(uuid.uuid4())
ds["_" + mrid] = {
    "_type": "BaseVoltage",
    "id": "_" + mrid,
    "IdentifiedObject.mRID": mrid,
    "IdentifiedObject.name": "150 kV",
    "BaseVoltage.nominalVoltage": "150",
}
assert ds.count_type("BaseVoltage") == 8
# ANCHOR_END: add

# ANCHOR: delete
del ds[line_id]
assert line_id not in ds

left = [
    terminal
    for terminal in ds.get_type("Terminal")
    if terminal.get("Terminal.ConductingEquipment") == line_id
]
assert len(left) == 2
# ANCHOR_END: delete

# ANCHOR: errors
try:
    ds["_x"] = {"_type": "ACLineSegmnt", "id": "_x"}
except ValueError as error:
    assert "ACLineSegmnt" in str(error)
# ANCHOR_END: errors
else:
    raise AssertionError("an unknown class was taken")
