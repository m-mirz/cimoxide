//! `cimox convert` on MATPOWER and UCTE-DEF files, run as a user runs it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn grids() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/benchmark-grids");
    assert!(
        dir.join("matpower").is_dir(),
        "benchmark-grids is a submodule: git submodule update --init testdata/benchmark-grids"
    );
    dir
}

/// A fresh directory for one test's output.
fn out(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("convert")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn cimox(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cimox"))
        .args(args)
        .output()
        .expect("run cimox")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn a_matpower_case_becomes_its_profiles() {
    let case = grids().join("matpower/case14.m");
    let dir = out("matpower");
    let run = cimox(&[
        "convert",
        case.to_str().unwrap(),
        "--out",
        dir.to_str().unwrap(),
    ]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    let written: Vec<String> = text(&run.stdout).lines().map(str::to_string).collect();
    let names: Vec<String> = ["_EQ.xml", "_SSH.xml", "_TP.xml", "_SV.xml", ".source.json"]
        .iter()
        .map(|end| dir.join(format!("case14{end}")).display().to_string())
        .collect();
    assert_eq!(written, names, "the written paths, on stdout");
    for path in &names {
        assert!(Path::new(path).is_file(), "{path}");
    }
    let stderr = text(&run.stderr);
    assert!(
        stderr.contains("note: mpc.gencost not converted"),
        "{stderr}"
    );
    assert!(stderr.contains("converted from MATPOWER"), "{stderr}");
}

#[test]
fn what_is_left_out_goes_beside_the_model() {
    let case = grids().join("matpower/case14.m");
    let dir = out("source");
    let run = cimox(&[
        "convert",
        case.to_str().unwrap(),
        "--out",
        dir.to_str().unwrap(),
    ]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    let kept = dir.join("case14.source.json");
    assert!(text(&run.stdout).ends_with(&format!("{}\n", kept.display())));
    let json = std::fs::read_to_string(kept).unwrap();
    assert!(json.contains("\"file\": \"case14.m\""), "{json}");
    assert_eq!(json.matches("\"table\":\"gencost\"").count(), 5, "{json}");

    let dir = out("no-source");
    let run = cimox(&[
        "convert",
        case.to_str().unwrap(),
        "--out",
        dir.to_str().unwrap(),
        "--no-source",
    ]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    assert!(!dir.join("case14.source.json").exists());
}

#[test]
fn a_ucte_file_becomes_one_zip() {
    let file = grids().join("powsybl-open-rao/files/cases/common/TestCase12Nodes.uct");
    let dir = out("ucte");
    let run = cimox(&[
        "convert",
        file.to_str().unwrap(),
        "--out",
        dir.to_str().unwrap(),
        "--zip",
    ]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    let zip = dir.join("TestCase12Nodes.zip");
    assert_eq!(text(&run.stdout).trim(), zip.display().to_string());
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
    let mut names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "TestCase12Nodes_EQ.xml",
            "TestCase12Nodes_SSH.xml",
            "TestCase12Nodes_TP.xml"
        ],
        "no SV: UCTE holds no state"
    );
    assert!(text(&run.stderr).contains("converted from UCTE-DEF"));
}

#[test]
fn a_psse_file_becomes_four_profiles() {
    // Its extension is in capitals, as Windows programs write it.
    let file = grids().join("powsybl-psse/illinois/synthetic/Illinois200.RAW");
    let dir = out("psse");
    let run = cimox(&[
        "convert",
        file.to_str().unwrap(),
        "--out",
        dir.to_str().unwrap(),
    ]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    for profile in ["EQ", "SSH", "TP", "SV"] {
        assert!(dir.join(format!("Illinois200_{profile}.xml")).exists());
    }
    assert!(text(&run.stderr).contains("converted from PSS/E"));
}

#[test]
fn the_options_reach_the_converter() {
    let case = grids().join("matpower/case14.m");
    let (with, without) = (out("breakers"), out("no-breakers"));
    for (dir, extra) in [(&with, None), (&without, Some("--no-breakers"))] {
        let mut args = vec![
            "convert",
            case.to_str().unwrap(),
            "--out",
            dir.to_str().unwrap(),
        ];
        args.extend(extra);
        args.extend(["--time", "2026-01-01T00:00:00Z"]);
        assert!(cimox(&args).status.success());
    }
    let eq = |dir: &Path| std::fs::read_to_string(dir.join("case14_EQ.xml")).unwrap();
    assert!(eq(&with).contains("cim:Breaker "));
    assert!(!eq(&without).contains("cim:Breaker "));
    assert!(eq(&with).contains("2026-01-01T00:00:00Z"));
}

#[test]
fn sequence_data_go_with_their_power_flow_data() {
    let raw = grids().join("powsybl-psse/IEEE_30_bus.raw");
    let dir = out("sequence");
    std::fs::create_dir_all(&dir).unwrap();
    let case = dir.join("grid.raw");
    std::fs::copy(&raw, &case).unwrap();
    let seq = "0 / IC\n1,'1',0,0.2,,,0,0.2,0,0.05\n0 / GENERATOR\n";
    let run = |files: &[&Path]| {
        let mut args = vec!["convert", "--out", dir.to_str().unwrap()];
        args.extend(files.iter().map(|f| f.to_str().unwrap()));
        cimox(&args)
    };
    let earthed = || {
        let text = std::fs::read_to_string(dir.join("grid_SC.xml")).unwrap_or_default();
        text.contains("SynchronousMachine.earthing>true")
    };
    assert!(run(&[&case]).status.success() && !earthed());
    // Named, whatever it is called.
    let other = dir.join("faults.seq");
    std::fs::write(&other, seq).unwrap();
    assert!(run(&[&case]).status.success() && !earthed());
    assert!(run(&[&other, &case]).status.success() && earthed());
    assert!(!run(&[&other]).status.success());
    // Beside it, by its name.
    std::fs::rename(&other, dir.join("grid.seq")).unwrap();
    let run = run(&[&case]);
    assert!(run.status.success() && earthed());
    let said = text(&run.stderr);
    assert!(said.contains("are those of grid.seq"), "{said}");
    let dynamic = "1 'GENCLS' 1 4 0 /\n1 'TGOV1' 1 0.05 0.5 1 0 1 5 0 /\n";
    std::fs::write(dir.join("grid.dyr"), dynamic).unwrap();
    assert!(
        cimox(&[
            "convert",
            case.to_str().unwrap(),
            "--out",
            dir.to_str().unwrap()
        ])
        .status
        .success()
    );
    let text = std::fs::read_to_string(dir.join("grid_DY.xml")).unwrap();
    assert!(text.contains("GovSteam0.mwbase"));
}

#[test]
fn what_cannot_be_converted_is_refused() {
    let case = grids().join("matpower/case14.m");
    let case = case.to_str().unwrap();
    let refused = |args: &[&str], says: &str| {
        let run = cimox(args);
        assert!(!run.status.success(), "{args:?}");
        assert!(
            text(&run.stderr).contains(says),
            "{args:?}: {}",
            text(&run.stderr)
        );
    };
    refused(&["convert", case, "--to", "json"], "convert to CGMES");
    refused(&["convert", case, "Cargo.toml.xml"], "on their own");
    refused(
        &["convert", "--to", "json", "a.xml", "--zip"],
        "for MATPOWER, UCTE-DEF",
    );
    let bad = out("bad");
    std::fs::create_dir_all(&bad).unwrap();
    let file = bad.join("broken.uct");
    std::fs::write(&file, "not a UCTE file\n").unwrap();
    refused(&["convert", file.to_str().unwrap()], "error converting");
}

#[test]
fn cgmes_2_4_files_are_named_in_a_warning() {
    let dir = out("cgmes24");
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str, ns: &str| {
        let path = dir.join(name);
        let xml = format!(
            r#"<rdf:RDF xmlns:cim="http://iec.ch/TC57/{ns}#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><cim:BaseVoltage rdf:ID="_{name}"/></rdf:RDF>"#
        );
        std::fs::write(&path, xml).unwrap();
        path.display().to_string()
    };
    let old = file("old.xml", "2013/CIM-schema-cim16");
    let new = file("new.xml", "CIM100");
    for command in [&["convert", "--to", "json"][..], &["import"], &["validate"]] {
        let run = cimox(&[command, &[&old, &new]].concat());
        let said = text(&run.stderr);
        assert!(said.contains("CGMES 2.4.15"), "{command:?}: {said}");
        assert!(
            said.contains("old.xml") && !said.contains("new.xml"),
            "{said}"
        );
        let run = cimox(&[command, &[new.as_str()]].concat());
        assert!(!text(&run.stderr).contains("2.4.15"), "{command:?}");
    }
}

#[test]
fn a_cgmes_2_4_set_becomes_3_0() {
    let dir = out("cgmes24-set");
    std::fs::create_dir_all(&dir).unwrap();
    let eq = dir.join("g_EQ.xml");
    std::fs::write(
        &eq,
        r#"<rdf:RDF xmlns:cim="http://iec.ch/TC57/2013/CIM-schema-cim16#" xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><md:FullModel rdf:about="urn:uuid:m"><md:Model.profile>http://entsoe.eu/CIM/EquipmentCore/3/1</md:Model.profile></md:FullModel><cim:BaseVoltage rdf:ID="_a"/><cim:GeneratingUnit rdf:ID="_g"><cim:GeneratingUnit.initialP>7</cim:GeneratingUnit.initialP></cim:GeneratingUnit></rdf:RDF>"#,
    )
    .unwrap();
    let eq = eq.to_str().unwrap();

    // The files keep their names, so where they go must be said, and differ.
    let run = cimox(&["convert", eq]);
    assert!(!run.status.success());
    assert!(text(&run.stderr).contains("--out"), "{}", text(&run.stderr));
    let run = cimox(&["convert", eq, "--out", dir.to_str().unwrap()]);
    assert!(!run.status.success());
    assert!(text(&run.stderr).contains("being converted"));
    assert!(std::fs::read_to_string(eq).unwrap().contains("cim16"));

    let to = dir.join("new");
    let run = cimox(&["convert", eq, "--out", to.to_str().unwrap()]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    let new = std::fs::read_to_string(to.join("g_EQ.xml")).unwrap();
    assert!(new.contains("CoreEquipment-EU/3.0") && !new.contains("cim16"));
    let kept = to.join("cgmes3.source.json");
    let json = std::fs::read_to_string(kept).unwrap();
    assert!(json.contains("GeneratingUnit.initialP"), "{json}");
}
