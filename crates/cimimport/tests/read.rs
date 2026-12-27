//! [`cimimport::read`]'s objects are those of the files [`cimimport::convert`]
//! writes, for a file of each kind; `dgs.rs` has its own.

mod objects;

use std::path::PathBuf;

#[test]
fn the_objects_are_those_of_the_files() {
    let grids = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/benchmark-grids");
    let files = [
        "matpower/case14.m",
        "matpower/case118.m",
        "pglib/pglib_opf_case300_ieee.m",
        "powsybl-open-rao/files/cases/common/TestCase12Nodes.uct",
        "powsybl-psse/IEEE_14_bus_completed_rev35.raw",
        "powsybl-psse/IEEE_14_bus_rev35.rawx",
        "powsybl-psse/illinois/literature-based/IEEE300Bus.raw",
    ];
    let files = files.map(|name| {
        let path = grids.join(name);
        let bytes = std::fs::read(&path).unwrap_or_else(|e| {
            panic!(
                "{}: {e}; benchmark-grids is a submodule: git submodule update --init testdata/benchmark-grids",
                path.display()
            )
        });
        (name, bytes)
    });
    for (name, bytes) in &files {
        objects::same(name, bytes);
    }
}
