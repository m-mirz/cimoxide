"""Count and look up objects, with the type index and with SPARQL.

    python examples/query.py [xml-files...]    # default: RealGrid, from the submodule
"""

import sys
from pathlib import Path

import cimoxide

REALGRID = Path(__file__).parents[3] / "testdata/CGMES-Test-Configurations/v3.0/RealGrid/RealGrid-Merged"
paths = sys.argv[1:] or [str(REALGRID / f"RealGrid_{p}.xml") for p in ("EQ", "SSH", "TP", "SV")]

ds = cimoxide.decode_files(paths)
print(f"{len(ds)} objects\n")

# by_type() gives the mRIDs of each class.
for name, mrids in sorted(ds.by_type().items(), key=lambda item: -len(item[1]))[:10]:
    print(f"{name:<30} {len(mrids):>6}")

# SPARQL can filter by value and follow references.
rows = ds.query("""
    SELECT ?name ?r ?kv WHERE {
        ?line a cim:ACLineSegment ;
              cim:IdentifiedObject.name ?name ;
              cim:ACLineSegment.r ?r ;
              cim:ConductingEquipment.BaseVoltage/cim:BaseVoltage.nominalVoltage ?kv .
    }
    ORDER BY DESC(?r) LIMIT 5
""")
print("\nLines with the highest resistance:")
for row in rows:
    print(f"{row['name']:<30} {row['r']:>8} ohm at {row['kv']} kV")
