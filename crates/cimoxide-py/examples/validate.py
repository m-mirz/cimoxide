"""Validate: the code of docs/tutorial/validate.md.

    python examples/validate.py [folder]    # default: MicroGrid, from the submodule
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

# ANCHOR: validate
findings = cimoxide.validate_files(belgium + boundary)
assert findings == []
# ANCHOR_END: validate

# ANCHOR: common
findings = cimoxide.validate_files(belgium + boundary, common=True)
for finding in findings:
    print(finding.severity, finding.rule_id, finding.object_id, finding.message)

assert [finding.rule_id for finding in findings] == [
    "all600:All-GENC1",
    "sm456:Model-angleReference",
]
# ANCHOR_END: common

# ANCHOR: boundary
findings = cimoxide.validate_files(belgium, common=True)
dangling = [f for f in findings if f.rule_id == "sm600:All-DanglingReferences"]
assert len(dangling) == 50
# ANCHOR_END: boundary

# ANCHOR: mistake
ds = cimoxide.decode_files(belgium)
line = ds["_17086487-56ba-4979-b8de-064025a6b4da"]
line["ACLineSegment.r"] = "-2.2"
ds[line["id"]] = line
ds.write_xml_files(out, ["EQ", "SSH", "TP", "SV"])

[finding] = cimoxide.validate_files(sorted(out.glob("*.xml")) + boundary)
assert finding.object_id == line["id"]
assert finding.property == "ACLineSegment.r"
assert finding.message == "The value is negative."
assert finding.severity == "sh:Violation"
# ANCHOR_END: mistake

# ANCHOR: silence
known = ["all600:All-GENC1", "sm456:Model-angleReference"]
findings = cimoxide.validate_files(belgium + boundary, common=True, silence=known)
assert findings == []
# ANCHOR_END: silence

# ANCHOR: quality
[finding] = cimoxide.validate_files(
    belgium + boundary, common=True, quality=True, silence=known
)
assert finding.rule_id == "quality:PowerTransformer.noTapChangerControl"
# ANCHOR_END: quality
tmp.cleanup()
