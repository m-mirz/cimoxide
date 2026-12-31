"""Work with Network Code files: the code of docs/tutorial/network-codes.md.

    python examples/network_codes.py [folder]    # default: ReliCapGrid, from the submodule
"""

import sys
import tempfile
from pathlib import Path

RELICAPGRID = "testdata/relicapgrid/Instance"
folder = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parents[3] / RELICAPGRID
out = Path(tempfile.mkdtemp(prefix="cimoxide-"))

# ANCHOR: read
import cimoxide

grid = sorted((folder / "Svedala/Grid/cimxml").glob("*.xml"))
contingencies = folder / "Svedala/NetworkCode/cimxml/Svedala_CO.xml"

ds = cimoxide.decode_files([*grid, contingencies])
assert ds.count_type("nc:OrdinaryContingency") == 85
assert ds.count_type("ACLineSegment") == 97
# ANCHOR_END: read

# ANCHOR: header
header = ds.get_type("nc:Dataset")[0]
assert header["title"] == "20220615_Svedala_CO_1.0.0"
assert header["conformsTo"][0] == "https://ap.cim4.eu/Contingency/2.3"
# ANCHOR_END: header

# ANCHOR: follow
element = ds["_19b26e88-58da-44eb-b3f4-ff5f5fc7171b"]
assert element["_type"] == "nc:ContingencyEquipment"

contingency = ds[element["ContingencyElement.Contingency"]]
line = ds[element["ContingencyEquipment.Equipment"]]
assert contingency["IdentifiedObject.name"] == "CO21_CL15"
assert (line["_type"], line["IdentifiedObject.name"]) == ("ACLineSegment", "CL15")
# ANCHOR_END: follow

# ANCHOR: query
rows = ds.query("""
    PREFIX nc:    <https://cim4.eu/ns/nc#>
    PREFIX nccim: <https://cim.ucaiug.io/ns#>

    SELECT ?contingency ?equipment WHERE {
        ?element nccim:ContingencyElement.Contingency ?co ;
                 nccim:ContingencyEquipment.Equipment ?eq .
        ?co a nc:ExceptionalContingency ;
            nccim:IdentifiedObject.name ?contingency .
        ?eq cim:IdentifiedObject.name ?equipment .
    }
    ORDER BY ?contingency ?equipment
""")
assert [(row["contingency"], row["equipment"]) for row in rows] == [
    ("CO1_CL7_and_CT72_T1_LAST", "CL7"),
    ("CO1_CL7_and_CT72_T1_LAST", "CT72_T1_LAST"),
    ("CO3", "NORRSELE_G1"),
    ("CO3", "NORRSELE_G2"),
]
# ANCHOR_END: query

# ANCHOR: missing
studied = {e["ContingencyEquipment.Equipment"] for e in ds.get_type("nc:ContingencyEquipment")}
missing = [line for line in ds.get_type("ACLineSegment") if line["id"] not in studied]
assert len(missing) == 38
# ANCHOR_END: missing

# ANCHOR: add
import uuid

line = next(line for line in missing if line["IdentifiedObject.name"] == "L1_ST1-ST4")
contingency, element = str(uuid.uuid4()), str(uuid.uuid4())

ds["_" + contingency] = {
    "_type": "nc:OrdinaryContingency",
    "id": "_" + contingency,
    "IdentifiedObject.mRID": contingency,
    "IdentifiedObject.name": "Loss of L1_ST1-ST4",
    "Contingency.normalMustStudy": "true",
}
ds["_" + element] = {
    "_type": "nc:ContingencyEquipment",
    "id": "_" + element,
    "IdentifiedObject.mRID": element,
    "IdentifiedObject.name": "L1_ST1-ST4",
    "ContingencyElement.Contingency": "_" + contingency,
    "ContingencyEquipment.Equipment": line["id"],
    "ContingencyEquipment.contingentStatus": "ContingencyEquipmentStatusKind.outOfService",
}
# ANCHOR_END: add

# ANCHOR: write
ds.write_xml_files(out, ["CO"])
# ANCHOR_END: write

written = cimoxide.decode_file(out / "CO.xml")
original = cimoxide.decode_file(contingencies)
assert set(written) - set(original) == {"_" + contingency, "_" + element}
assert all(written[mrid] == original[mrid] for mrid in original)
assert written["_" + element] == ds["_" + element]

# ANCHOR: validate
from collections import Counter

findings = cimoxide.validate_files([*grid, out / "CO.xml"])
violations = Counter(f.rule_id for f in findings if f.severity == "sh:Violation")
assert violations == {
    "com:All-DanglingReferences": 88,
    "co:ContingencyEquipment.Equipment-valueType": 87,
    "equ:ActivePowerLimit.normalValue-valueRange": 1,
}
# ANCHOR_END: validate

# ANCHOR: complete
organisations = folder / "commonData/NetworkCode/cimxml/Org-NineRealms_CD.xml"
findings = cimoxide.validate_files(
    [*grid, organisations, out / "CO.xml"],
    silence=["co:ContingencyEquipment.Equipment-valueType"],
)
dangling = [f for f in findings if f.rule_id == "com:All-DanglingReferences"]
assert [(f.object_id, f.property) for f in dangling] == [(header["id"], "requires")]
# ANCHOR_END: complete

# ANCHOR: added
assert not [f for f in findings if f.object_id in ("_" + contingency, "_" + element)]
# ANCHOR_END: added
