"""Change a value, write the profiles to a directory and read them again.

    python examples/edit.py [xml-files...]    # default: RealGrid, from the submodule
"""

import sys
import tempfile
from pathlib import Path

import cimoxide

REALGRID = Path(__file__).parents[3] / "testdata/CGMES-Test-Configurations/v3.0/RealGrid/RealGrid-Merged"
paths = sys.argv[1:] or [str(REALGRID / f"RealGrid_{p}.xml") for p in ("EQ", "SSH", "TP", "SV")]

ds = cimoxide.decode_files(paths)

# An element is a copy: change it, then assign it back.
mrid = ds.by_type()["ACLineSegment"][0]
line = ds[mrid]
print(f"{line['IdentifiedObject.name']}: r = {line['ACLineSegment.r']}")
line["ACLineSegment.r"] = "0.15"
ds[mrid] = line

out = Path(tempfile.mkdtemp(prefix="cimoxide-"))
ds.write_xml_files(str(out), ["EQ", "SSH", "TP", "SV"])
again = cimoxide.decode_files([str(path) for path in sorted(out.glob("*.xml"))])
print(f"{out}: {len(again)} of {len(ds)} objects, r = {again[mrid]['ACLineSegment.r']}")
