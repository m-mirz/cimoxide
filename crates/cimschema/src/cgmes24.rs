//! CGMES 2.4.15's profile files, which do not say what they are as those of 3.0 do.
//!
//! ENTSO-E publishes them on the branch `cgmes-v2-4` of `application-profiles-library`. They
//! have no `owl:versionIRI` and no PROF descriptors, so what those give is read from the
//! content or written out here:
//!
//! - **A constraint file** names its profile in its `@base`
//!   (`http://entsoe.eu/CIM/Topology/4/1/Constraints`), **a vocabulary** as the fixed value of
//!   its version class's `entsoeURI`. Either binds `cim:` to CIM16.
//! - **Equipment** comes in four variants, for a file with the core profile alone and for one
//!   that also has operation data, short-circuit data or both. Each is complete, closed
//!   shapes included, so exactly one of them holds for a file: the one for the profiles its
//!   header declares together ([`file_tags`]). Neither `@base` nor the fixed values tell them
//!   apart (two constraint files share a base, and every vocabulary names all three
//!   profiles), but a class and an attribute only one of the additions has do.

use crate::profile_file::Role;

/// The profiles: the IRI a file's header declares, and the code. The equipment file's three
/// and the boundary's two are declared side by side.
pub const PROFILES: [(&str, &str); 12] = [
    ("http://entsoe.eu/CIM/EquipmentCore/3/1", "EQ"),
    ("http://entsoe.eu/CIM/EquipmentOperation/3/1", "OP"),
    ("http://entsoe.eu/CIM/EquipmentShortCircuit/3/1", "SC"),
    ("http://entsoe.eu/CIM/EquipmentBoundary/3/1", "EQBD"),
    (
        "http://entsoe.eu/CIM/EquipmentBoundaryOperation/3/1",
        "EQBD",
    ),
    ("http://entsoe.eu/CIM/SteadyStateHypothesis/1/1", "SSH"),
    ("http://entsoe.eu/CIM/Topology/4/1", "TP"),
    ("http://entsoe.eu/CIM/TopologyBoundary/3/1", "TPBD"),
    ("http://entsoe.eu/CIM/StateVariables/4/1", "SV"),
    ("http://entsoe.eu/CIM/DiagramLayout/3/1", "DL"),
    ("http://entsoe.eu/CIM/GeographicalLocation/2/1", "GL"),
    ("http://entsoe.eu/CIM/Dynamics/3/1", "DY"),
];

/// The code of the file header's classes, as in CGMES 3.0.
const HEADER: &str = "FH";

/// What a file is for, as its content tells, or `None` for a file that is none of these: a
/// profile's code, `EQ+OP`, `EQ+SC` or `EQ+OP+SC` for the equipment's variants, or
/// `FH` for the header.
pub(crate) fn part(text: &str, role: Role) -> Option<&'static str> {
    let code = match role {
        Role::Shapes => {
            let base = base(text)?.strip_suffix("/Constraints")?;
            if base == "http://iec.ch/TC57/61970-552/ModelDescription" {
                return Some(HEADER);
            }
            match base {
                // The variants' own bases are no profiles.
                "http://entsoe.eu/CIM/EquipmentCoreOperation/3/1"
                | "http://entsoe.eu/CIM/EquipmentCoreShortCircuit/3/1" => "EQ",
                _ => PROFILES.iter().find(|(iri, _)| *iri == base)?.1,
            }
        }
        Role::Vocabulary => {
            let fixed = (PROFILES.iter()).find(|(iri, _)| text.contains(&format!(">{iri}<")));
            match fixed {
                Some((_, code)) => code,
                None if text.contains("ModelDescription/1#FullModel\"") => HEADER,
                None => return None,
            }
        }
        _ => return None,
    };
    if code != "EQ" {
        return Some(code);
    }
    let operation = has_name(text, "Analog");
    let short_circuit = has_name(text, "ACLineSegment.r0");
    Some(match (operation, short_circuit) {
        (false, false) => "EQ",
        (true, false) => "EQ+OP",
        (false, true) => "EQ+SC",
        (true, true) => "EQ+OP+SC",
    })
}

/// The code of a part's classes and attributes: that of the profile the part adds.
pub(crate) fn vocabulary_code(part: &'static str) -> &'static str {
    match part {
        "EQ+OP" => "OP",
        "EQ+SC" => "SC",
        "EQ+OP+SC" => "EQ",
        other => other,
    }
}

/// The tag of a part's shapes, as [`crate::shacl::cgmes_manifest`] has them for CGMES 3.0.
pub(crate) fn shape_tag(part: &'static str) -> &'static str {
    match part {
        HEADER => "HDR",
        other => other,
    }
}

/// The tags of the shapes for a file with these profiles: their codes, but for the
/// equipment's the one of the variant they make up together.
pub fn file_tags(profiles: &[String]) -> Vec<String> {
    let has = |code: &str| profiles.iter().any(|p| p == code);
    let mut tags: Vec<String> = (profiles.iter())
        .filter(|p| !matches!(p.as_str(), "EQ" | "OP" | "SC"))
        .cloned()
        .collect();
    if has("EQ") || has("OP") || has("SC") {
        let mut tag = "EQ".to_string();
        for addition in ["OP", "SC"] {
            if has(addition) {
                tag = format!("{tag}+{addition}");
            }
        }
        tags.push(tag);
    }
    tags
}

/// The `@base` of a Turtle file.
fn base(text: &str) -> Option<&str> {
    let rest = text[text.find("@base")? + "@base".len()..].trim_start();
    rest.strip_prefix('<')?.split_once('>').map(|(iri, _)| iri)
}

/// Whether the name is in `text` as a whole, after a prefix or a `#`.
fn has_name(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        matches!(before, Some(':' | '#'))
            && !after.is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes(base: &str, body: &str) -> Option<&'static str> {
        part(&format!("@base   <{base}> .\n{body}"), Role::Shapes)
    }

    #[test]
    fn a_constraint_file_is_known_by_its_base() {
        let topology = "http://entsoe.eu/CIM/Topology/4/1/Constraints";
        assert_eq!(shapes(topology, ""), Some("TP"));
        let header = "http://iec.ch/TC57/61970-552/ModelDescription/Constraints";
        assert_eq!(shapes(header, ""), Some("FH"));
        assert_eq!(shapes("http://example.org/Constraints", ""), None);
    }

    #[test]
    fn the_equipment_variants_are_told_apart_by_content() {
        let core = "http://entsoe.eu/CIM/EquipmentCore/3/1/Constraints";
        let (analog, r0) = (
            "sh:targetClass cim:Analog .",
            "sh:path cim:ACLineSegment.r0;",
        );
        assert_eq!(shapes(core, "cim:AnalogValue"), Some("EQ"));
        assert_eq!(shapes(core, analog), Some("EQ+OP"));
        assert_eq!(shapes(core, r0), Some("EQ+SC"));
        assert_eq!(shapes(core, &format!("{analog} {r0}")), Some("EQ+OP+SC"));
    }

    #[test]
    fn a_file_has_one_equipment_tag() {
        let tags =
            |codes: &[&str]| file_tags(&codes.iter().map(|c| c.to_string()).collect::<Vec<_>>());
        assert_eq!(tags(&["EQ"]), ["EQ"]);
        assert_eq!(tags(&["EQ", "SC"]), ["EQ+SC"]);
        assert_eq!(tags(&["EQ", "OP", "SC"]), ["EQ+OP+SC"]);
        assert_eq!(tags(&["SV", "TP"]), ["SV", "TP"]);
    }
}
