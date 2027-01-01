"""Tests for ModelSet."""

import os

import cimoxide
import pytest

TESTDATA = os.path.join(os.path.dirname(__file__), "../../../testdata")


def td(name: str) -> str:
    return os.path.join(TESTDATA, name)


FILES = ["test_shacl_EQ_001.xml", "test_001.xml"]


@pytest.mark.parametrize("options", [{}, {"common": True}, {"strict": True, "profiles": ["EQ"]}])
def test_it_finds_what_validate_files_finds(options):
    paths = [td(name) for name in FILES]
    model = cimoxide.ModelSet(paths)
    expected = [repr(v) for v in cimoxide.validate_files(paths, **options)]
    assert expected
    # Twice, as validating leaves the files as they are.
    for _ in range(2):
        assert [repr(v) for v in model.validate(**options)] == expected


def test_its_dataset_is_the_merged_files():
    paths = [td(name) for name in FILES]
    model = cimoxide.ModelSet(paths)
    assert len(model) == 2
    dataset = model.dataset()
    assert sorted(dataset) == sorted(cimoxide.decode_files(paths))
    del dataset[next(iter(dataset))]
    assert len(model.dataset()) == len(dataset) + 1


def test_a_missing_file_is_an_error():
    with pytest.raises(RuntimeError):
        cimoxide.ModelSet([td("no_such_file.xml")])
