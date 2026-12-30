"""Query with SPARQL: the code of docs/tutorial/query.md.

    python examples/query.py [folder]    # default: MicroGrid, from the submodule
"""

import sys
from pathlib import Path

import cimoxide

MICROGRID = "testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase"
folder = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parents[3] / MICROGRID

belgium = sorted((folder / "MicroGrid-BE-MAS").glob("*.xml"))
boundary = sorted((folder / "MicroGrid-BD-MAS").glob("*.xml"))
ds = cimoxide.decode_files(belgium + boundary)

# ANCHOR: select
rows = ds.query("""
    SELECT ?name ?r WHERE {
        ?line a cim:ACLineSegment ;
              cim:IdentifiedObject.name ?name ;
              cim:ACLineSegment.r ?r .
        FILTER(?r > 2)
    }
    ORDER BY ?name
""")
assert rows == [
    {"name": "BE-Line_1", "r": "2.2"},
    {"name": "BE-Line_6", "r": "5.203"},
    {"name": "BE-Line_7", "r": "4.6"},
]
# ANCHOR_END: select

# ANCHOR: path
rows = ds.query("""
    SELECT ?name ?kv WHERE {
        ?line a cim:ACLineSegment ;
              cim:IdentifiedObject.name ?name ;
              cim:ConductingEquipment.BaseVoltage/cim:BaseVoltage.nominalVoltage ?kv .
    }
    ORDER BY ?name
""")
assert rows[0] == {"name": "BE-Line_1", "kv": "220"}
# ANCHOR_END: path

# ANCHOR: join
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
    ORDER BY ?name
""")
assert rows[0] == {"name": "BE-Load_1", "p": "200", "v": "115.5"}
# ANCHOR_END: join

# ANCHOR: total
rows = ds.query("SELECT (SUM(?p) AS ?total) WHERE { ?load cim:EnergyConsumer.p ?p }")
assert float(rows[0]["total"]) == 401
# ANCHOR_END: total

# ANCHOR: ask
assert ds.query("ASK { ?line a cim:ACLineSegment }") is True
assert ds.query("ASK { ?breaker a cim:Breaker }") is False
# ANCHOR_END: ask

# ANCHOR: object
rows = ds.query("""
    SELECT ?line WHERE {
        ?line a cim:ACLineSegment ; cim:IdentifiedObject.name "BE-Line_1"
    }
""")
assert rows == [{"line": "urn:uuid:17086487-56ba-4979-b8de-064025a6b4da"}]

line = ds["_" + rows[0]["line"].removeprefix("urn:uuid:")]
assert line["_type"] == "ACLineSegment"
# ANCHOR_END: object
