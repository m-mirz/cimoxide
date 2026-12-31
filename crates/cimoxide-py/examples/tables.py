"""Turn a model into pandas tables: the code of docs/howto/pandas.md. Needs pandas.

    python examples/tables.py [folder]    # default: MicroGrid, from the submodule
"""

import sys
from pathlib import Path

import cimoxide

MICROGRID = "testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase"
folder = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parents[3] / MICROGRID

belgium = sorted((folder / "MicroGrid-BE-MAS").glob("*.xml"))
boundary = sorted((folder / "MicroGrid-BD-MAS").glob("*.xml"))

# ANCHOR: table
import pandas as pd

ds = cimoxide.decode_files(belgium + boundary)
lines = pd.DataFrame(ds.get_type("ACLineSegment")).set_index("id")
# ANCHOR_END: table

assert len(lines) == 7

# ANCHOR: numbers
numbers = ["Conductor.length", "ACLineSegment.r", "ACLineSegment.x"]
lines[numbers] = lines[numbers].apply(pd.to_numeric)
assert lines["Conductor.length"].sum() == 295
# ANCHOR_END: numbers

# ANCHOR: join
voltages = pd.DataFrame(ds.get_type("BaseVoltage")).set_index("id")
kv = pd.to_numeric(voltages["BaseVoltage.nominalVoltage"])
lines["kV"] = lines["ConductingEquipment.BaseVoltage"].map(kv)
assert lines.groupby("kV")["Conductor.length"].sum().to_dict() == {220: 45, 225: 145, 380: 105}
# ANCHOR_END: join

# ANCHOR: query
rows = ds.query("""
    SELECT ?name ?p ?v WHERE {
        ?load a cim:ConformLoad ;
              cim:IdentifiedObject.name ?name ;
              cim:EnergyConsumer.p ?p .
        ?terminal cim:Terminal.ConductingEquipment ?load ;
                  cim:Terminal.TopologicalNode ?node .
        ?voltage cim:SvVoltage.TopologicalNode ?node ;
                 cim:SvVoltage.v ?v .
    }
""")
loads = pd.DataFrame(rows).set_index("name").apply(pd.to_numeric)
assert loads["p"].sum() == 401
# ANCHOR_END: query

# ANCHOR: back
for mrid, r in (lines["ACLineSegment.r"] * 1.1).items():
    line = ds[mrid]
    line["ACLineSegment.r"] = str(r)
    ds[mrid] = line
# ANCHOR_END: back

changed = pd.to_numeric(pd.DataFrame(ds.get_type("ACLineSegment")).set_index("id")["ACLineSegment.r"])
assert (changed / lines["ACLineSegment.r"]).round(9).eq(1.1).all()
