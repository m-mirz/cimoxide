SHACL_GLOB := CGMES-AP/CGMES/SHACL/*.ttl

.PHONY: all generate build test clean python-dev python-build

all: generate build test

generate:
	mkdir -p crates/cimmodel/src/generated crates/cimvalidation/src crates/cimoxide-py/python/cimoxide
	cargo run -p cimoxide-gen

build:
	cargo build --workspace

test:
	cargo test --workspace

python-dev:
	cd crates/cimoxide-py && maturin develop --release

python-build:
	cd crates/cimoxide-py && maturin build --release

clean:
	cargo clean
	rm -rf crates/cimmodel/src/generated
	rm -f crates/cimvalidation/src/cgmes_shapes.rs crates/cimvalidation/src/cgmes_profiles.rs crates/cimvalidation/src/nc_shapes.rs crates/cimvalidation/src/nc_profiles.rs
