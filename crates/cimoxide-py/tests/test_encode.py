"""Tests for encoding a CimDataset back to CGMES and NC profile XML."""

import os
import re

import pytest

import cimoxide

TESTDATA = os.path.join(os.path.dirname(__file__), "../../../testdata")
PST_EQ = os.path.join(
    os.path.dirname(__file__),
    "..",
    "..",
    "..",
    "testdata",
    "CGMES-Test-Configurations",
    "v3.0",
    "PST",
    "PST_PhaseTapChangerTable_Type3",
    "PST_Type3_EQ.xml",
)


def td(name: str) -> str:
    return os.path.join(TESTDATA, name)


def test_to_xml_for_profile_structure():
    ds = cimoxide.decode_file(td("test_shacl_EQ_001.xml"))
    xml = ds.to_xml_for_profile("EQ")
    assert "xmlns:cim=" in xml
    assert "rdf:about=" in xml or "rdf:ID=" in xml
    assert "rdf:resource=" in xml


def test_to_xml_for_profile_round_trip():
    ds = cimoxide.decode_file(td("test_shacl_EQ_001.xml"))
    xml = ds.to_xml_for_profile("EQ")
    ds2 = cimoxide.decode_str(xml)
    assert len(ds2) > 0


def test_to_xml_for_profile_unknown_is_an_error():
    ds = cimoxide.decode_file(td("test_shacl_EQ_001.xml"))
    with pytest.raises(RuntimeError, match="UNKNOWN_PROFILE"):
        ds.to_xml_for_profile("UNKNOWN_PROFILE")


def test_to_xml_for_an_nc_profile():
    """Every NC object comes back, both dataset headers among them; the CGMES
    breaker the contingency names belongs to the CGMES profiles."""
    ds = cimoxide.decode_file(td("test_nc_CO_002.xml"))
    again = cimoxide.decode_str(ds.to_xml_for_profile("CO"))
    nc = [m for m, e in ds.entries().items() if e["_type"].startswith("nc:")]
    assert sorted(again.mrids()) == sorted(nc)
    assert len(nc) == len(ds) - 1


def test_to_xml_writes_the_whole_dataset():
    ds = cimoxide.decode_file(td("test_shacl_EQ_001.xml"))
    again = cimoxide.decode_str(ds.to_xml())
    assert sorted(again.mrids()) == sorted(ds.mrids())


def test_write_xml_files_writes_and_reloads(tmp_path):
    ds = cimoxide.decode_file(td("test_shacl_EQ_001.xml"))
    ds.write_xml_files(str(tmp_path), ["EQ", "SSH"])

    eq_path = tmp_path / "EQ.xml"
    ssh_path = tmp_path / "SSH.xml"
    assert eq_path.exists()
    assert ssh_path.exists()

    ds_eq = cimoxide.decode_file(str(eq_path))
    assert len(ds_eq) > 0


def test_write_xml_files_creates_missing_dir(tmp_path):
    ds = cimoxide.decode_file(td("test_shacl_EQ_001.xml"))
    out_dir = tmp_path / "nested" / "out"
    ds.write_xml_files(str(out_dir), ["EQ"])
    assert (out_dir / "EQ.xml").exists()


def test_full_model_header_preserved():
    if not os.path.exists(PST_EQ):
        return  # skip if CGMES-Test-Configurations submodule not initialized

    ds = cimoxide.decode_file(PST_EQ)
    xml = ds.to_xml_for_profile("EQ")

    assert 'rdf:about="urn:uuid:7b5b1bad-bc28-644c-8416-bc3125789aa3"' in xml
    assert "<md:Model.scenarioTime>2021-05-03T05:00:00Z</md:Model.scenarioTime>" in xml
    assert "<md:Model.version>1</md:Model.version>" in xml
    assert "urn:uuid:cimoxide-EQ" not in xml


def test_full_model_header_synthesized_when_absent():
    if not os.path.exists(PST_EQ):
        return  # skip if CGMES-Test-Configurations submodule not initialized

    # This dataset only decoded the EQ file, so it has no SSH FullModel entry.
    ds = cimoxide.decode_file(PST_EQ)
    xml = ds.to_xml_for_profile("SSH")

    # The synthesized header gets its own urn:uuid id and every property the Header
    # profile makes mandatory, inheriting scenario values from the decoded EQ header.
    assert re.search(r'<md:FullModel rdf:about="urn:uuid:[0-9a-f-]{36}">', xml)
    assert "7b5b1bad-bc28-644c-8416-bc3125789aa3" not in xml
    assert "<md:Model.profile>http://iec.ch/TC57/ns/CIM/SteadyStateHypothesis-EU/3.0</md:Model.profile>" in xml
    assert "<md:Model.scenarioTime>2021-05-03T05:00:00Z</md:Model.scenarioTime>" in xml
    assert "<md:Model.modelingAuthoritySet>http://www.pse.pl/OperationalPlanning</md:Model.modelingAuthoritySet>" in xml
    for field in ("created", "description", "version"):
        assert f"<md:Model.{field}>" in xml

    # Encoding is a pure function of the dataset.
    assert xml == cimoxide.decode_file(PST_EQ).to_xml_for_profile("SSH")
