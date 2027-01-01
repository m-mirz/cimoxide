from .cimoxide import (
    PyCimDataset as CimDataset,
    PyCimDatasetIter,
    PyModelSet as ModelSet,
    PyViolation as Violation,
    validate_files,
)

__all__ = [
    "CimDataset",
    "ModelSet",
    "Violation",
    "decode_file",
    "decode_files",
    "decode_str",
    "validate_files",
]


def decode_file(path) -> CimDataset:
    """Parse a single CGMES RDF/XML file, given as text or a ``Path``."""
    return CimDataset.decode_file(path)


def decode_files(paths) -> CimDataset:
    """Parse multiple CGMES RDF/XML files, merging them into one dataset."""
    return CimDataset.decode_files(paths)


def decode_str(content: str) -> CimDataset:
    """Parse CGMES RDF/XML from a string."""
    return CimDataset.decode_str(content)
