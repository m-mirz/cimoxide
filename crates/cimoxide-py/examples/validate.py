"""Validate a model and list the findings by rule.

    python examples/validate.py [xml-files...]    # default: RealGrid, from the submodule
"""

import sys
from collections import Counter
from pathlib import Path

import cimoxide

REALGRID = Path(__file__).parents[3] / "testdata/CGMES-Test-Configurations/v3.0/RealGrid/RealGrid-Merged"
paths = sys.argv[1:] or [str(REALGRID / f"RealGrid_{p}.xml") for p in ("EQ", "SSH", "TP", "SV")]

findings = cimoxide.validate_files(paths, common=True, quality=True)
for (severity, rule), count in Counter((v.severity, v.rule_id) for v in findings).most_common():
    example = next(v for v in findings if v.rule_id == rule)
    print(f"{count:>6}  {severity:<9}  {rule}\n        {example.message}")
