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


def test_strict_reports_the_rules_as_written():
    path = td("test_sparql_SV_SOLVED_003.xml")
    rule = "svs456:SvVoltage.v-absoluteLimit"

    def rules(**kwargs):
        found = cimoxide.validate_files([path], profiles=["SV"], solved=True, **kwargs)
        return {v.rule_id for v in found}

    assert rule not in rules(strict=True)
    if not os.environ.get("CIMOXIDE_PROFILES"):
        assert rule in rules()


PROFILES = os.path.join(os.path.dirname(__file__), "../../..")


def test_validate_runs_the_queries_of_loaded_files():
    # The SvVoltage query reads cim:SvVoltage.ToplogicalNode (sic), so it does not report
    # SVV.BAD, which the built-in rule does.
    path = [td("test_sparql_SV_SOLVED_003.xml")]
    rules = {v.rule_id for v in cimoxide.validate_files(path, profiles=["SV"], solved=True)}
    loaded = bool(os.environ.get("CIMOXIDE_PROFILES"))
    assert ("svs456:SvVoltage.v-absoluteLimit" in rules) != loaded


def test_cgmes_2_4_15_is_checked_by_its_own_rules():
    grid = os.path.join(PROFILES, "testdata/benchmark-grids/entsoe-cgmes-2.4.15/microgrid-t4")
    files = [os.path.join(grid, f) for f in sorted(os.listdir(grid)) if f.endswith(".xml")]
    rules = {v.rule_id for v in cimoxide.validate_files(files, common=True, strict=True)}
    assert "eqcs:Terminal.RegulatingControl-cardinality" in rules
    assert "cimoxide:File.unknownProfile" not in rules
