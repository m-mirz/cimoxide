"""Tests for validate_files()."""

import os
import cimoxide

TESTDATA = os.path.join(os.path.dirname(__file__), "../../../testdata")


def td(name: str) -> str:
    return os.path.join(TESTDATA, name)


def test_validate_returns_list():
    result = cimoxide.validate_files([td("test_shacl_EQ_001.xml")], profiles=["EQ"])
    assert isinstance(result, list)


def test_validate_violations_have_expected_fields():
    violations = cimoxide.validate_files([td("test_shacl_EQ_001.xml")], profiles=["EQ"])
    for v in violations:
        assert isinstance(v.object_id, str)
        assert isinstance(v.rule_id, str)
        assert isinstance(v.name, str)
        assert isinstance(v.class_, str)
        assert isinstance(v.property, str)
        assert isinstance(v.message, str)
        assert isinstance(v.severity, str)
        assert isinstance(v.description, str)


def test_validate_repr():
    violations = cimoxide.validate_files([td("test_shacl_EQ_001.xml")], profiles=["EQ"])
    if violations:
        r = repr(violations[0])
        assert isinstance(r, str)
        assert len(r) > 0


def test_validate_violation_type():
    violations = cimoxide.validate_files([td("test_shacl_EQ_001.xml")], profiles=["EQ"])
    for v in violations:
        assert isinstance(v, cimoxide.Violation)


def test_validate_profiles_for_a_file_without_a_header():
    path = td("test_shacl_EQ_001.xml")
    # Nothing says which rules apply: none run, and a warning says so.
    [warning] = cimoxide.validate_files([path])
    assert (warning.rule_id, warning.severity) == ("cimoxide:File.noHeader", "sh:Warning")

    def rules(*profiles):
        return {v.rule_id for v in cimoxide.validate_files([path], profiles=list(profiles))}

    assert "equ:Conductor.length-length" in rules("EQ")
    assert "equ:Conductor.length-length" not in rules("SSH")


def test_validate_silence_removes_rule():
    path = td("test_shacl_EQ_001.xml")
    violations = cimoxide.validate_files([path], profiles=["EQ"])
    rule_to_silence = violations[0].rule_id
    silenced = cimoxide.validate_files([path], profiles=["EQ"], silence=[rule_to_silence])
    assert silenced
    assert all(v.rule_id != rule_to_silence for v in silenced)


def test_validate_quality_flag():
    result = cimoxide.validate_files([td("test_shacl_EQ_001.xml")], quality=True)
    assert isinstance(result, list)


def test_validate_common_flag():
    result = cimoxide.validate_files([td("test_shacl_EQ_001.xml")], common=True)
    assert isinstance(result, list)


PROFILES = os.path.join(os.path.dirname(__file__), "../../..")


def test_validate_sparql_needs_the_profile_files():
    # The queries come from CIMOXIDE_PROFILES, read once per process: unset at the first
    # call, it stays unset, so this runs in a process of its own when the variable is set.
    if os.environ.get("CIMOXIDE_PROFILES"):
        return
    import pytest

    with pytest.raises(ValueError, match="CIMOXIDE_PROFILES"):
        cimoxide.validate_files([td("test_sparql_SV_SOLVED_003.xml")], sparql=True)


def test_validate_sparql_runs_the_profiles_queries():
    if not os.environ.get("CIMOXIDE_PROFILES"):
        return
    # The SvVoltage query reads cim:SvVoltage.ToplogicalNode (sic), so where the
    # hand-written rule reports SVV.BAD, the query does not.
    path = [td("test_sparql_SV_SOLVED_003.xml")]
    hand = {v.rule_id for v in cimoxide.validate_files(path, profiles=["SV"], solved=True)}
    queried = {
        v.rule_id
        for v in cimoxide.validate_files(path, profiles=["SV"], solved=True, sparql=True)
    }
    assert "svs456:SvVoltage.v-absoluteLimit" in hand
    assert "svs456:SvVoltage.v-absoluteLimit" not in queried
