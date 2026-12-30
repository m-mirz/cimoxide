"""Read a model: the code of docs/tutorial/read.md.

    python examples/guide/read.py [folder]    # default: MicroGrid, from the submodule
"""

import sys
from pathlib import Path

MICROGRID = "testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase"
folder = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parents[4] / MICROGRID

# ANCHOR: read
import cimoxide

belgium = sorted((folder / "MicroGrid-BE-MAS").glob("*.xml"))
boundary = sorted((folder / "MicroGrid-BD-MAS").glob("*.xml"))

ds = cimoxide.decode_files(belgium + boundary)

assert len(belgium) == 7
assert len(ds) == 556
# ANCHOR_END: read

# ANCHOR: boundary
line = ds["_17086487-56ba-4979-b8de-064025a6b4da"]
voltage = line["ConductingEquipment.BaseVoltage"]

assert voltage in ds
assert voltage not in cimoxide.decode_files(belgium)
# ANCHOR_END: boundary

# ANCHOR: classes
assert ds.count_type("ACLineSegment") == 7
assert ds.count_type("Substation") == 2

for name, ids in ds.by_type().items():
    print(name, len(ids))
# ANCHOR_END: classes

# ANCHOR: headers
for header in ds.get_type("FullModel"):
    print(header["Model.profile"], header["Model.scenarioTime"], header["Model.version"])

eq = ds["urn:uuid:095c6b30-255d-40d5-85fe-2c9fe6c9846d"]
assert eq["Model.profile"] == [
    "http://iec.ch/TC57/ns/CIM/CoreEquipment-EU/3.0",
    "http://iec.ch/TC57/ns/CIM/ShortCircuit-EU/3.0",
]
# ANCHOR_END: headers

# ANCHOR: errors
try:
    cimoxide.decode_file("missing_SSH.xml")
except RuntimeError as error:
    assert "missing_SSH.xml" in str(error)
# ANCHOR_END: errors
else:
    raise AssertionError("a missing file was read")
