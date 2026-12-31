"""The scripts in examples/, which the tutorial in docs/tutorial/ shows, and the benchmark,
run as a reader would: from another directory, on their own model."""

import os
import subprocess
import sys
import tempfile
from pathlib import Path

import pytest

ROOT = Path(__file__).parents[3]
EXAMPLES = sorted((ROOT / "crates/cimoxide-py/examples").glob("*.py"))
RELICAPGRID = {"network_codes"}  # the others use the CGMES test configurations
PANDAS = {"tables"}


def run(script, *args):
    data = "relicapgrid/Instance" if script.stem in RELICAPGRID else "CGMES-Test-Configurations/v3.0"
    if not (ROOT / "testdata" / data).exists():
        pytest.skip(f"testdata/{data}: submodule not initialised")
    if script.stem in PANDAS:
        pytest.importorskip("pandas")
    # Some write a whole model to the temporary directory, which goes with this one.
    with tempfile.TemporaryDirectory() as tmp:
        done = subprocess.run(
            [sys.executable, str(script), *args],
            cwd=tmp,
            env={**os.environ, "TMPDIR": tmp, "TEMP": tmp, "TMP": tmp},
            capture_output=True,
            text=True,
        )
    assert done.returncode == 0, done.stderr


def test_there_are_examples():
    assert EXAMPLES


@pytest.mark.parametrize("script", EXAMPLES, ids=lambda path: path.stem)
def test_example(script):
    run(script)


def test_benchmark():
    run(ROOT / "scripts/bench_realgrid.py", "1")
