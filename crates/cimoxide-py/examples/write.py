"""Write: the code of docs/tutorial/write.md.

    python examples/write.py [folder]    # default: MicroGrid, from the submodule
"""

import sys
import tempfile
from pathlib import Path

import cimoxide

MICROGRID = "testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase"
folder = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parents[3] / MICROGRID

belgium = sorted((folder / "MicroGrid-BE-MAS").glob("*.xml"))
boundary = sorted((folder / "MicroGrid-BD-MAS").glob("*.xml"))

tmp = tempfile.TemporaryDirectory()
out = Path(tmp.name)

# ANCHOR: write
ds = cimoxide.decode_files(belgium)  # without the boundary

line = ds["_17086487-56ba-4979-b8de-064025a6b4da"]
line["ACLineSegment.r"] = "2.5"
ds[line["id"]] = line

profiles = ["EQ", "SSH", "TP", "SV", "DL", "GL", "DY"]
ds.write_xml_files(out, profiles)  # out/EQ.xml, out/SSH.xml, ...
# ANCHOR_END: write

# ANCHOR: again
again = cimoxide.decode_files(sorted(out.glob("*.xml")))
assert again.entries() == ds.entries()
# ANCHOR_END: again

# ANCHOR: text
xml = ds.to_xml_for_profile("SSH")
assert xml.startswith("<?xml")
# ANCHOR_END: text

# ANCHOR: header
import uuid

old = "urn:uuid:095c6b30-255d-40d5-85fe-2c9fe6c9846d"  # the EQ file's header

header = ds[old]
header["id"] = "urn:uuid:" + str(uuid.uuid4())
header["Model.version"] = "002"
header["Model.Supersedes"] = old

del ds[old]
ds[header["id"]] = header
ds.write_xml_files(out, ["EQ"])
# ANCHOR_END: header

[written] = cimoxide.decode_file(out / "EQ.xml").get_type("FullModel")
assert written == header
assert f'Model.Supersedes rdf:resource="{old}"' in (out / "EQ.xml").read_text(encoding="utf-8")
tmp.cleanup()
