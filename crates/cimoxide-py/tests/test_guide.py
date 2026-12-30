"""The scripts that the tutorial in docs/tutorial/ shows, run as a reader would."""

import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).parents[3]
GUIDE = Path(__file__).parents[1] / "examples/guide"
MICROGRID = ROOT / "testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase"


@pytest.mark.parametrize("script", sorted(GUIDE.glob("*.py")), ids=lambda path: path.stem)
def test_guide_script(script, tmp_path):
    if not MICROGRID.exists():
        pytest.skip("CGMES-Test-Configurations submodule not initialised")
    run = subprocess.run(
        [sys.executable, str(script), str(MICROGRID)], cwd=tmp_path, capture_output=True, text=True
    )
    assert run.returncode == 0, run.stderr
