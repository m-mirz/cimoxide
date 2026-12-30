"""Paths as ``pathlib.Path``, and errors that name the file."""

from pathlib import Path

import pytest

import cimoxide

TESTDATA = Path(__file__).parents[3] / "testdata"
EQ = TESTDATA / "test_009_EQ.xml"
TP = TESTDATA / "test_009_TP.xml"


def test_paths_and_strings_are_equal(tmp_path):
    assert cimoxide.decode_file(EQ).entries() == cimoxide.decode_file(str(EQ)).entries()
    ds = cimoxide.decode_files([EQ, str(TP)])
    assert ds.entries() == cimoxide.decode_files([str(EQ), str(TP)]).entries()

    shacl = TESTDATA / "test_shacl_EQ_001.xml"
    findings = [repr(v) for v in cimoxide.validate_files([shacl])]
    assert findings
    assert findings == [repr(v) for v in cimoxide.validate_files([str(shacl)])]

    ds.write_xml_files(tmp_path / "out", ["EQ"])
    assert (tmp_path / "out" / "EQ.xml").exists()


@pytest.mark.parametrize("read", [cimoxide.decode_files, cimoxide.validate_files])
def test_an_error_names_the_file(read, tmp_path):
    missing = tmp_path / "missing_SSH.xml"
    with pytest.raises(RuntimeError, match="missing_SSH.xml"):
        read([EQ, missing])

    broken = tmp_path / "broken_TP.xml"
    broken.write_text("<rdf:RDF><a></b></rdf:RDF>")
    with pytest.raises(RuntimeError, match="broken_TP.xml"):
        read([EQ, broken])


def test_a_write_error_names_the_path(tmp_path):
    blocked = tmp_path / "blocked"
    blocked.write_text("")
    with pytest.raises(RuntimeError, match="blocked"):
        cimoxide.decode_file(EQ).write_xml_files(blocked / "out", ["EQ"])
