# Validation

`cimgen` resolves the SHACL Turtle files into shape tables (`cgmes_shapes.rs`: 849 shapes,
18,681 checks; `nc_shapes.rs`: 2,014 shapes, 14,889 checks), which `crates/cimvalidation/src/bag.rs`
interprets element by element. On RealGrid `cimox validate` takes about 1.4 s. Which file
applies to which profile comes from NCP's manifests for NC and from
`crates/cimschema/src/shacl/cgmes_manifest.rs` for CGMES, which ships none. Profiles are detected
from the file header (`md:Model.profile`, or NC's `dcterms:conformsTo`); for a file without
one, or whose header names no known profile, `--profiles` names them. Without that no profile's
rules run on it, which the warning `cimoxide:File.noHeader` or `cimoxide:File.unknownProfile` says.

- A concrete `sh:targetClass` matches that class only; an abstract one (3 of 1,487 CGMES
  targets) matches its concrete subclasses. Data carries no `rdfs:subClassOf`, and the APL
  is written for literal matching.
- `sh:datatype`, `sh:nodeKind` and `sh:closed` are checked against the text as written, so a
  malformed number or an undeclared property is reported.
- A finding is reported once per element and rule (with [loaded files](#the-profiles-own-queries) or
  [`--strict`](#the-built-in-rules-as-written---strict), as often as SHACL gives it).
- `IdentifiedObject.mRID-cardinality` does not ask for an mRID where a CGMES file only adds to an
  object (`rdf:about`). The SSH shape for `cim:Equipment` does, and as written would report 9,070
  objects on RealGrid, whose EQ file has the mRIDs.
- The 186 CGMES `sh:sparql` constraints and NCP's 35 are hand-written in
  `crates/cimvalidation/src/sparql/`. NCP's Complex files run once on the merged dataset.
- Not covered for NC, reported as skips: 119 `cim16:`/`cim17:` target classes.

## Simplification rules applied during import

Specific to this tool; they may not hold for other engines.

| Rule | Constraint removed / rewritten | Reason |
|------|-------------------------------|--------|
| 3 | `sh:minCount 0` | Vacuously true |
| 4 | `sh:minCount 0` + `sh:maxCount 1` → `sh:maxCount 1` | Rule 3; the upper bound stays as a duplicate check |
| 5 | `sh:minCount 1` + `sh:maxCount 1` → `sh:Required` | "Exactly one", checked once |
| 6 | single-value `sh:in` → `sh:hasValue` | Equivalent |

## Skipped constraints

From `cargo run -p cimoxide-gen -- --skip-report`; the total matches the `Skipped` column of
the profile table below.

| Count | Category | Reason |
|------:|---------|--------|
| 178 | SPARQL-derived | `sh:sparql` constraints and `sh:SPARQLTarget` targets; hand-written instead (counted per `(property, component, sh:name)` entry, so not 186) |
| 2 | Instance count of a class | `sh:targetNode` + `[ sh:inversePath rdf:type ]`; hand-written (`GeographicalRegion-EQ__4`, `TopologicalIsland-instance`, plus `All-HGEN2`) |
| 6 | Target class not in the schema | Upstream defects (see below), or rule labels used as classes, all backing hand-written `sh:sparql` rules |
| 3 | Unresolvable value list | Upstream defects: `cim:CSConverter` (×2), empty `sh:in ()` |
| 7 | `sh:nodeKind` on compound/`rdf:type` paths | Blank-node-ness is not visible after decoding; the class half is checked |
| **196** | **Total** | |

cimgo covers the same 74 TTL files and also counts 12,269 non-`sh:sparql` constraints;
compare per file with the `PERFILE` lines of `--rule-report`:
`awk -F'\t' '{print $2, $5}'` on each tool's sorted `grep PERFILE` output, then `diff`.

## Upstream SHACL TTL defects

| File | Rule / shape | Defect |
|------|------|--------|
| 302 Dynamics Complex | `C:302:DY:GovHydroIEEE0.pmin:valueRangePair` | `sh:lessThan cim:GovHydroIEEE.pmax` — should be `GovHydroIEEE0.pmax` |
| 302 Dynamics Complex | `C:302:DY:PFVArType1IEEEVArController.vvtmin:valueRangePair` | `PVFArType1…` — should be `PFVArType1…` |
| 302 Dynamics Complex | `C:302:DY:ExcDC1A.efdmin:valueRangePair` | `ExcDC1A.edfmax` — should be `efdmax` |
| 302 Dynamics Complex | `C:302:DY:PssIEEE4B.vhmin:valueRangePair` | `PssIEEE4V.vhmax` — should be `PssIEEE4B.vhmax` |
| 600-2 Dynamics InverseAssociation | `SynchronousMachineDynamics.CrossCompoundTurbineGovernorDyanmics-cardinality` | class misspelt `Dyanmics` |
| 600-2 Dynamics InverseAssociation | `SynchronousMachineDynamics.CrossCompoundTurbineGovernorDynamics-cardinality` | no such field; RDFS has `High`/`LowPressureSynchronousMachineDynamics` |
| 600-2 Dynamics InverseAssociation | `CsConverter.CSCDynamics-cardinality` | `CSCDynamics.CsConverter` — RDFS spells `CSConverter` |
| 600-2 Dynamics InverseAssociation | `VCompIEEEType2.GenICompensationForGenJ-cardinality` | RDFS spells `VcompIEEEType2` |
| 600-2 Dynamics InverseAssociation | `WindContQIEC.WindTurbineType3or4IEC-cardinality` | RDFS spells `WIndContQIEC` |
| 600-2 Dynamics InverseAssociation | `sh:targetClass` list | `cim:GovHydroIEEE1` does not exist |
| 457 Dynamics CrossProfile (×2) | `CSCDynamics.CSConverter-valueType` | `sh:in (cim:CSConverter)` — class is `CsConverter` |
| 301 Operation Complex | `C:301:OP:AccumulatorValue.value:valueRange` | field removed in CGMES 3.0 |
| 600-2 Operation Simple | `Measurement.Terminal-valueType` | empty `sh:in ()` |
| 600-2 SV Simple | `SvStatus.ConductingEquipment-valueType` | `sh:in` lists only `CsConverter`/`VsConverter`; the built-in rules run it per SV file, where it is silent |

## SHACL Rules by Profile

From `cargo run -p cimoxide-gen -- --rule-report` (grouping: `ttl_group_label` in
`crates/cimgen/src/shacl/ttl_report.rs`). "Checks" counts distinct `(path, component, sh:name)`
patterns in the table; "Total" is every non-`sh:sparql` constraint in the group's TTL files.
The table checks 98.4% of them.

| Profile Group | Checks | Skipped | Total |
|---------------|-------:|--------:|------:|
| Equipment (EQ) | 1135 | 66 | 1201 |
| Steady State Hypothesis (SSH) | 226 | 39 | 265 |
| Dynamics (DY) | 9770 | 43 | 9813 |
| State Variables (SV) | 130 | 12 | 142 |
| Short Circuit (SC) | 326 | 7 | 333 |
| Common / AllProfiles | 161 | 23 | 184 |
| Topology (TP) | 45 | 3 | 48 |
| DiagramLayout (DL) | 87 | 1 | 88 |
| Operation (OP) | 193 | 2 | 195 |
| **Total** | **12073** | **196** | **12269** |

## SPARQL Check Coverage

`sh:sparql` constraints are implemented as hand-written functions in
`crates/cimvalidation/src/sparql/`, each tagged with the source rule's ID and name. `--rule-report`
resolves the call graph from each group's `validate()` and matches the resulting
`Violation.name`s against the TTL files' `sh:name`s (split on `|`, so counts are per rule
name, not per shape). Re-run it after changing checks. `C:600:ALL:NA:PROF10` counts toward
Common without TTL backing.

| Profile Group | Implemented | TTL Total | Coverage |
|---------------|-------------:|----------:|---------:|
| Equipment (EQ) | 68 | 68 | 100.0% |
| Steady State Hypothesis (SSH) | 39 | 39 | 100.0% |
| Dynamics (DY) | 40 | 40 | 100.0% |
| State Variables (SV) | 11 | 11 | 100.0% |
| Short Circuit (SC) | 7 | 7 | 100.0% |
| Common / AllProfiles | 16 | 16 | 100.0% |
| Topology (TP) | 3 | 3 | 100.0% |
| DiagramLayout (DL) | 1 | 1 | 100.0% |
| Operation (OP) | 1 | 1 | 100.0% |
| CIMdesk quality | 15 | n/a | n/a |
| **Total** | **186** | **186** | **100.0%** |

### CGMES 2.4.15

[Models of 2.4.15](data.md#cgmes-2415) are checked by ENTSO-E's rules for that version, built in like those of 3.0.
There is one constraint file for each profile, and four for equipment: with or without operation and
short-circuit data. A file is checked by those of its own profiles, and equipment by the one for the
profiles its header declares together. The class of an object referred to is looked up in all files. None of
ENTSO-E's rules is about the whole model; cimoxide's own quality checks (`--quality`) are, and run as for 3.0.

With `--strict` the findings are those of the loaded files. RealGrid takes 0.6 s and 290 MB, against 2.7 s and
830 MB with them loaded, where the one query among the rules needs the RDF store.

## The profiles' own queries

Where a family's rules are loaded from files (`CIMOXIDE_PROFILES`), all of them are the files': the
shapes, and the `sh:select` queries of the `sh:sparql` constraints, run as written with oxigraph
through `cimsparql` (220 constraints in `CGMES-AP` and `NC-AP`). Shapes the table has no form for are
written as queries too (`cimschema::shacl::as_query`, 21 constraints): those whose objects a query
selects (`sh:SPARQLTarget`: PROF10, dangling references) and the instance counts under
[Skipped constraints](#skipped-constraints). One that cannot be written so is not checked, which a
warning says. Of the hand-written rules only cimoxide's own are left: the quality checks and the rules
for unbalanced grids.

`All-HGEN2` (a file without a header) does not run: its shape has no target, as ENTSO-E's file has
them inside an `sh:or`. `cimoxide:File.noHeader` reports such a file.

A family without loaded files keeps its built-in shapes and hand-written rules. A query that fails is
reported as `cimoxide:Sparql.failed`.

The findings are then the results SHACL defines, as other engines report them, also where a rule is
known to be wrong. What the built-in rules leave out or sum up is reported:

- an mRID missing where a file only adds to an object;
- a class that a profile's list lacks, looked up in all files: `SvStatus.ConductingEquipment-valueType`
  fails for nearly every `SvStatus` ([defects](#upstream-shacl-ttl-defects));
- a result for each value that fails, each shape and each row of a query, so a finding can occur twice;
- the missing object, not the one that refers to it, as the object of a dangling reference. The
  message names one that does.

One difference is left: a rule about the whole model is reported on `global`, or on the object its
query names, not on the placeholder node it targets.

There is no way to run the hand-written rules on loaded files: they are those of the profiles cimoxide
was built with. The queries take longer and hold the model in an RDF store too: RealGrid takes 5.4 s
and 1,050 MB, against 1.1 s and 380 MB without loaded files. Most of that is filling the store, on one
thread; the queries then run in parallel.

The queries need the `sparql-shapes` feature of `cimoxide-validation`, on in all programs and the
wheel. A build without it warns and runs the hand-written rules.

A model's files go into one store as their merge, where a triple two files both state counts
once, and an NC file also into a named graph of its own for the rules run on each file.
CGMES's constraints run on the merge, as ENTSO-E's reference
validation runs the Complex files they sit in, gated by their file's profile and solved state
(`cgmes_manifest::sparql_tags`); NC's follow its manifests, per file or on the merge. `$this`
is joined with the shape's targets, matched literally, and `$PATH` replaced by its path, so a
query runs once. On merged RealGrid the 105 that apply take 5.9 s; the store holds the model a
second time.

By default the two do not find the same: several queries cannot report what their description says, and the
hand-written rules implement the description. `crates/cimvalidation/tests/sparql_shapes.rs` runs
both on the rules' fixtures and the CGMES conformance sets and fails on any difference not
listed with its reason. Of the 36 listed, 17 queries can never fire (misspelt or undefined
names such as `SvVoltage.ToplogicalNode`, `STRENDS(str(?value), ".")` for a whole number,
contradictory filters, grouping by the counted terminal, a `HAVING` on a count that is unbound
there), 4 check less than they describe, 5 reach the topology only through ConnectivityNodes, and 10
read the rule differently (the focus, the solved state, per file).

## The built-in rules as written (`--strict`)

`cimox validate --strict`, or `strict=True` in Python, reports what the built-in rules give as
written, as loaded files do, without reading them: the results listed above, and the queries'
findings where they differ from the hand-written rules, which `sparql/strict.rs` has. It is for
comparing with other SHACL engines. RealGrid takes 1.4 s and 420 MB with it. Where files are loaded it changes
nothing, as their rules always run so.

The test above holds strict to the queries too, without exceptions and with the number of findings, on
the same models and fixtures. On models damaged in many places at once, a few rules still count
differently from their query, or report another object; loaded files are exact there. So are they
where two files give one object different values: the built-in rules see the later file's.

## CIMdesk quality checks (`--quality`)

`crates/cimvalidation/src/sparql/quality.rs` implements 14 checks not in the CGMES SHACL files
(the coverage table shows 15 names because `quality:Conductor.noLocation` covers AC and DC
lines separately).

| Class | Check |
|-------|-------|
| *(global)* | No `TapChangerControl`s / `RegulatingControl`s / `ShuntCompensator`s found |
| *(global)* | No `Location` objects associated with line segments |
| `Substation` | No child `VoltageLevel`s |
| `ControlArea` | No child objects |
| `ACLineSegment` | `x / r` ratio too large |
| `BaseVoltage` | Two instances share the same `nominalVoltage` |
| `PowerTransformer` | Both ends have the same `nominalVoltage` |
| `ConnectivityNode` | Only one `Terminal` connected |
| `Disconnector` | Connects nodes in different `VoltageLevel`s |
| `ConformLoad` | Not in the same `EquipmentContainer` as its `TopologicalNode`s |
| `RegulatingControl` | Target voltage 10–20 % off the regulated node's `nominalVoltage` |
| EQBD `BaseVoltage` | MRID not listed in the equipment boundary dataset |
