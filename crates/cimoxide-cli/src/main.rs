mod sarif;

use std::path::PathBuf;
use std::process;

/// Unwrap a `Result`, or print `"{context}: {error}"` to stderr and exit(1).
fn or_die<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) -> T {
    result.unwrap_or_else(|e| {
        eprintln!("{context}: {e}");
        process::exit(1);
    })
}

/// Decode each file on its own, warning of those that are CGMES 2.4.15.
fn decode_files(
    paths: &[&std::path::Path],
) -> Result<Vec<cimmodel::CimDataset>, Box<dyn std::error::Error>> {
    let datasets = cimmodel::CimDataset::decode_files_parallel_separate(paths)?;
    let old: Vec<String> = paths
        .iter()
        .zip(&datasets)
        .filter(|(_, ds)| ds.is_cgmes_2_4())
        .map(|(path, _)| path.display().to_string())
        .collect();
    if !old.is_empty() {
        eprintln!(
            "warning: CGMES 2.4.15, read as CGMES 3.0; what 3.0 renamed or dropped \
             (types of limits, boundary data) is not understood; `cimox convert` turns it into 3.0: {}",
            old.join(", ")
        );
    }
    Ok(datasets)
}

fn merged(datasets: Vec<cimmodel::CimDataset>) -> cimmodel::CimDataset {
    datasets
        .into_iter()
        .reduce(|mut a, b| {
            a.merge(b);
            a
        })
        .unwrap_or_default()
}

fn usage() -> ! {
    eprintln!("Usage:");
    eprintln!("  cimox import [--json] <xml-files...>");
    eprintln!(
        "  cimox convert <case.m | file.uct | file.raw [file.seq] [file.dyr] | file.rawx | file.dgs | file.xiidm | file.jiidm | net.json ...> [--out <dir/>] [--zip]"
    );
    eprintln!(
        "                [--no-breakers] [--no-name-grouping] [--time <2026-01-01T00:00:00Z>] [--no-source]"
    );
    eprintln!("  cimox convert <CGMES 2.4.15 xml-files...> --out <dir/> [--zip] [--no-source]");
    eprintln!("  cimox convert --to json <xml-files...> [--out <output.json>]");
    eprintln!("  cimox convert --to xml  <input.json>   [--out <output.xml>]");
    eprintln!("  cimox convert --to xml  <input.json>   --profile EQ,SSH [--out <dir/>]");
    eprintln!("  cimox validate [--profiles EQ,SSH,...] [--solved] [--not-solved]");
    eprintln!("                 [--common] [--quality] [--silence rule1,rule2]");
    eprintln!("                 [--format text|json|sarif] <xml-files...>");
    #[cfg(feature = "sparql")]
    {
        eprintln!("                 [--sparql=files|builtin|both]  (with CIMOXIDE_PROFILES)");
        eprintln!("  cimox query  --query \"SELECT ...\" | --file <query.rq>");
        eprintln!("               [--format text|json|csv|tsv] <xml-files...>");
    }
    process::exit(1);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
    }
    if args[0] == "import" {
        cmd_import(&args[1..]);
        return;
    }
    if args[0] == "validate" {
        cmd_validate(&args[1..]);
        return;
    }
    if args[0] == "query" {
        #[cfg(feature = "sparql")]
        {
            cmd_query(&args[1..]);
            return;
        }
        #[cfg(not(feature = "sparql"))]
        {
            eprintln!("error: this build has no SPARQL support");
            eprintln!("hint: rebuild with `cargo build -p cimoxide-cli --features sparql`");
            process::exit(1);
        }
    }
    if args[0] != "convert" {
        usage();
    }

    let mut to_format: Option<String> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut profile_str: Option<String> = None;
    let mut input_files: Vec<PathBuf> = Vec::new();
    let mut import = cimimport::Options::default();
    let mut zip = false;
    let mut keep_source = true;

    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--to" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --to requires an argument");
                    usage();
                }
                to_format = Some(args[i].clone());
            }
            "--out" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --out requires an argument");
                    usage();
                }
                out_path = Some(PathBuf::from(&args[i]));
            }
            "--profile" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --profile requires an argument");
                    usage();
                }
                profile_str = Some(args[i].clone());
            }
            "--zip" => zip = true,
            "--no-source" => keep_source = false,
            "--no-breakers" => import.breakers = false,
            "--no-name-grouping" => import.name_grouping = false,
            "--time" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --time requires an argument");
                    usage();
                }
                import.time = Some(args[i].clone());
            }
            arg if !arg.starts_with('-') => {
                input_files.push(PathBuf::from(arg));
            }
            unknown => {
                eprintln!("error: unknown flag: {unknown}");
                usage();
            }
        }
        i += 1;
    }

    // MATPOWER, UCTE-DEF, PSS/E, DGS, IIDM and pandapower files convert to CGMES, whatever else
    // is asked. What a `.json` file is, its contents say: CIM objects are kept as JSON too.
    let convertible = |p: &PathBuf| {
        let name = p.to_string_lossy();
        cimimport::convertible(&name)
            || cimimport::adds(&name)
            || cimimport::may_be(&name)
                && std::fs::read(p).is_ok_and(|b| cimimport::Format::told(&name, &b).is_some())
    };
    if !input_files.is_empty() && input_files.iter().all(convertible) {
        if to_format.as_deref().is_some_and(|f| f != "cgmes") || profile_str.is_some() {
            eprintln!(
                "error: MATPOWER, UCTE-DEF, PSS/E, DGS, IIDM and pandapower files convert to CGMES; drop --to and --profile"
            );
            usage();
        }
        cmd_import_convert(&input_files, out_path.as_deref(), zip, keep_source, &import);
        return;
    }
    if input_files.iter().any(convertible) {
        eprintln!(
            "error: convert MATPOWER, UCTE-DEF, PSS/E, DGS, IIDM or pandapower files on their own, not with CIM files"
        );
        usage();
    }
    // A CGMES 2.4.15 set converts to 3.0 when nothing else is asked.
    let xml = |p: &PathBuf| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml"));
    if to_format.as_deref().is_none_or(|f| f == "cgmes")
        && profile_str.is_none()
        && import == cimimport::Options::default()
        && !input_files.is_empty()
        && input_files.iter().all(xml)
    {
        cmd_cgmes24(&input_files, out_path.as_deref(), zip, keep_source);
        return;
    }
    if zip || !keep_source || !import.breakers || !import.name_grouping || import.time.is_some() {
        eprintln!(
            "error: --zip, --no-breakers, --no-name-grouping, --time and --no-source are for MATPOWER, UCTE-DEF, PSS/E, DGS, IIDM and pandapower files (--zip and --no-source for CGMES 2.4.15 sets too)"
        );
        usage();
    }

    let format = to_format.as_deref().unwrap_or_else(|| {
        eprintln!("error: --to <json|xml> is required");
        usage();
    });

    if input_files.is_empty() {
        eprintln!("error: at least one input file is required");
        usage();
    }

    match format {
        "json" => cmd_to_json(&input_files, out_path.as_deref()),
        "xml" => {
            let profiles: Vec<&str> = profile_str
                .as_deref()
                .map(|s| s.split(',').collect())
                .unwrap_or_default();
            cmd_to_xml(&input_files[0], out_path.as_deref(), &profiles);
        }
        other => {
            eprintln!("error: unknown format '{other}', expected 'json' or 'xml'");
            usage();
        }
    }
}

/// Each MATPOWER, UCTE-DEF, PSS/E, DGS, IIDM or pandapower file converted to CGMES: its profiles written
/// into `out` (default the current directory), or one `<stem>.zip` there.
/// With `keep_source` the values the conversion left out go into
/// `<stem>.source.json` beside them, not into the zip: it is no part of the model.
/// A PSS/E case's sequence and dynamic data (`.seq`, `.dyr`) go with it where they are named too, or
/// are beside it by the same name.
/// The written paths go to stdout, what the conversion decided to stderr.
fn cmd_import_convert(
    files: &[PathBuf],
    out: Option<&std::path::Path>,
    zip: bool,
    keep_source: bool,
    options: &cimimport::Options,
) {
    let dir = out.unwrap_or_else(|| std::path::Path::new("."));
    or_die(
        std::fs::create_dir_all(dir),
        &format!("error creating directory {}", dir.display()),
    );
    let names: Vec<String> = files.iter().map(|f| f.to_string_lossy().into()).collect();
    for (name, mut added) in or_die(cimimport::gather(&names), "error") {
        let file = std::path::Path::new(&name);
        if added.is_empty() {
            added = cimimport::beside(&name, |name| std::path::Path::new(name).is_file());
        }
        let read = |name: &str| or_die(std::fs::read(name), &format!("error reading {name}"));
        let bytes = read(&name);
        let added: Vec<(String, Vec<u8>)> = added
            .into_iter()
            .map(|name| (name.clone(), read(&name)))
            .collect();
        let added: Vec<(&str, &[u8])> = added
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let model = or_die(
            cimimport::convert_with(&name, &bytes, &added, options),
            &format!("error converting {name}"),
        );
        let format = cimimport::Format::told(&name, &bytes).map_or("", cimimport::Format::name);
        for note in &model.notes {
            eprintln!("{name}: note: {note}");
        }
        if zip {
            let stem = file
                .file_stem()
                .map_or("model".into(), |s| s.to_string_lossy());
            let path = dir.join(format!("{stem}.zip"));
            or_die(
                write_zip(&path, &model.files),
                &format!("error writing {}", path.display()),
            );
            println!("{}", path.display());
        } else {
            for (file_name, xml) in &model.files {
                let path = dir.join(file_name);
                or_die(
                    std::fs::write(&path, xml),
                    &format!("error writing {}", path.display()),
                );
                println!("{}", path.display());
            }
        }
        if keep_source {
            let stem = file.file_stem().unwrap_or_default().to_string_lossy();
            let of = file.file_name().unwrap_or_default().to_string_lossy();
            write_source(dir, model.source.file(&stem, &of));
        }
        eprintln!(
            "{name}: converted from {format}, {} file(s), {} note(s)",
            model.files.len(),
            model.notes.len()
        );
    }
}

/// A CGMES 2.4.15 model set converted to CGMES 3.0, into `out`, or into one
/// `cgmes3.zip` there. The files keep their names, so `out` must be said, and
/// must not be where they are. With `keep_source` the values that have no place
/// in 3.0 go into `cgmes3.source.json` there.
fn cmd_cgmes24(files: &[PathBuf], out: Option<&std::path::Path>, zip: bool, keep_source: bool) {
    let texts: Vec<(String, String)> = files
        .iter()
        .map(|f| {
            let name = f.display().to_string();
            let text = or_die(std::fs::read_to_string(f), &format!("error reading {name}"));
            (name, text)
        })
        .collect();
    let set: Vec<(&str, &str)> = texts
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    let model = or_die(cimimport::cgmes24(&set), "error converting to CGMES 3.0");
    let Some(dir) = out else {
        eprintln!("error: --out <dir/> is required: the converted files keep their names");
        usage();
    };
    or_die(
        std::fs::create_dir_all(dir),
        &format!("error creating directory {}", dir.display()),
    );
    for note in &model.notes {
        eprintln!("note: {note}");
    }
    let write_kept = || {
        if keep_source {
            let names = files.iter().filter_map(|f| f.file_name());
            let names: Vec<_> = names.map(|n| n.to_string_lossy()).collect();
            write_source(dir, model.source.file("cgmes3", &names.join(", ")));
        }
    };
    if zip {
        let path = dir.join("cgmes3.zip");
        or_die(
            write_zip(&path, &model.files),
            &format!("error writing {}", path.display()),
        );
        println!("{}", path.display());
        write_kept();
        return;
    }
    let sources: Vec<PathBuf> = files.iter().filter_map(|f| f.canonicalize().ok()).collect();
    for (name, _) in &model.files {
        let path = dir.join(name);
        if path.canonicalize().is_ok_and(|p| sources.contains(&p)) {
            eprintln!(
                "error: {} is a file being converted; choose another --out",
                path.display()
            );
            process::exit(1);
        }
    }
    for (name, xml) in &model.files {
        let path = dir.join(name);
        or_die(
            std::fs::write(&path, xml),
            &format!("error writing {}", path.display()),
        );
        println!("{}", path.display());
    }
    write_kept();
}

/// The file of what a conversion left out, if anything, into `dir`.
fn write_source(dir: &std::path::Path, file: Option<(String, String)>) {
    if let Some((name, text)) = file {
        let path = dir.join(name);
        or_die(
            std::fs::write(&path, text),
            &format!("error writing {}", path.display()),
        );
        println!("{}", path.display());
    }
}

/// `files` as `(name, text)` in a deflated zip at `path`.
fn write_zip(path: &std::path::Path, files: &[(String, String)]) -> Result<(), String> {
    use std::io::Write as _;
    let out = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipWriter::new(out);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, text) in files {
        zip.start_file(name.as_str(), options)
            .map_err(|e| e.to_string())?;
        zip.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// Say which objects are of classes no class table knows, and what became of
/// them: nothing else would.
fn warn_unknown<'a>(datasets: impl IntoIterator<Item = &'a cimmodel::CimDataset>, fate: &str) {
    let mut unknown: std::collections::BTreeMap<&str, usize> = Default::default();
    for ds in datasets {
        for (class, n) in ds.unknown_classes() {
            *unknown.entry(class).or_default() += n;
        }
    }
    if unknown.is_empty() {
        return;
    }
    let mut named: Vec<&str> = unknown.keys().copied().take(3).collect();
    if unknown.len() > named.len() {
        named.push("…");
    }
    eprintln!(
        "warning: {} object(s) of {} class(es) no profile has {fate}: {} \
         (`cimox import` lists them)",
        unknown.values().sum::<usize>(),
        unknown.len(),
        named.join(", ")
    );
}

fn cmd_to_json(xml_files: &[PathBuf], out: Option<&std::path::Path>) {
    let paths: Vec<&std::path::Path> = xml_files.iter().map(PathBuf::as_path).collect();
    let ds = or_die(decode_files(&paths).map(merged), "error decoding XML");
    warn_unknown([&ds], "left out of the JSON");
    let json = cimmodel::convert::dataset_to_json(&ds);
    let text = or_die(
        serde_json::to_string_pretty(&json),
        "error serializing JSON",
    );
    write_output(&text, out);
}

fn cmd_to_xml(json_file: &std::path::Path, out: Option<&std::path::Path>, profiles: &[&str]) {
    let src = or_die(
        std::fs::read_to_string(json_file),
        &format!("error reading {}", json_file.display()),
    );
    let ds = or_die(
        cimmodel::convert::dataset_from_json(&src),
        "error parsing JSON",
    );

    if profiles.is_empty() {
        let xml = or_die(
            cimmodel::convert::dataset_to_xml(&ds),
            "error generating XML",
        );
        write_output(&xml, out);
        return;
    }

    if profiles.len() > 1 {
        let dir = out.unwrap_or_else(|| {
            eprintln!("error: --out <dir/> is required when multiple --profile codes are given");
            usage();
        });
        if !dir.is_dir() {
            or_die(
                std::fs::create_dir_all(dir),
                &format!("error creating directory {}", dir.display()),
            );
        }
        for &code in profiles {
            let xml = or_die(
                cimmodel::convert::dataset_to_xml_for_profile(&ds, code),
                &format!("error generating XML for profile {code}"),
            );
            let path = dir.join(format!("{code}.xml"));
            or_die(
                std::fs::write(&path, &xml),
                &format!("error writing {}", path.display()),
            );
        }
    } else {
        let code = profiles[0];
        let xml = or_die(
            cimmodel::convert::dataset_to_xml_for_profile(&ds, code),
            &format!("error generating XML for profile {code}"),
        );
        write_output(&xml, out);
    }
}

fn write_output(text: &str, out: Option<&std::path::Path>) {
    match out {
        Some(path) => or_die(
            std::fs::write(path, text),
            &format!("error writing {}", path.display()),
        ),
        None => print!("{text}"),
    }
}

fn cmd_import(args: &[String]) {
    let mut input_files: Vec<PathBuf> = Vec::new();
    let mut output_json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                output_json = true;
            }
            arg if !arg.starts_with('-') => {
                input_files.push(PathBuf::from(arg));
            }
            unknown => {
                eprintln!("error: unknown flag: {unknown}");
                usage();
            }
        }
        i += 1;
    }

    if input_files.is_empty() {
        eprintln!("error: at least one input file is required");
        usage();
    }

    struct FileResult {
        name: String,
        count: usize,
    }

    // Decode all files in parallel, collecting per-file counts before merging.
    let paths: Vec<&std::path::Path> = input_files.iter().map(PathBuf::as_path).collect();
    let datasets = or_die(decode_files(&paths), "error decoding input");

    let mut per_file: Vec<FileResult> = Vec::new();
    let mut combined = cimmodel::CimDataset::new();
    for (path, ds) in input_files.iter().zip(datasets) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        per_file.push(FileResult {
            name,
            count: ds.entries.len(),
        });
        combined.merge(ds);
    }

    let total = combined.entries.len();
    let mut type_counts: Vec<(String, usize)> = combined
        .by_type
        .iter()
        .map(|(t, v)| (t.clone(), v.len()))
        .collect();
    type_counts.sort_by(|a, b| a.0.cmp(&b.0));
    let unknown = combined.unknown_classes();

    if output_json {
        let files_json: Vec<serde_json::Value> = per_file
            .iter()
            .map(|f| serde_json::json!({ "file": f.name, "count": f.count }))
            .collect();
        let type_map: serde_json::Map<String, serde_json::Value> = type_counts
            .iter()
            .map(|(t, n)| (t.clone(), serde_json::Value::from(*n)))
            .collect();
        let mut summary = serde_json::json!({
            "total": total,
            "files": files_json,
            "type_counts": type_map,
        });
        if !unknown.is_empty() {
            summary["unknown_classes"] = serde_json::json!(unknown);
        }
        println!("{}", serde_json::to_string_pretty(&summary).unwrap());
    } else {
        println!(
            "Total elements: {} (from {} file(s))\n",
            total,
            per_file.len()
        );
        for f in &per_file {
            println!("  {}: {} elements", f.name, f.count);
        }
        if !type_counts.is_empty() {
            println!("\nBy type:");
            for (t, n) in &type_counts {
                println!("  {:<50} {}", t, n);
            }
        }
        if !unknown.is_empty() {
            println!("\nOf classes no profile has, not counted above:");
            for (t, n) in &unknown {
                println!("  {:<50} {}", t, n);
            }
        }
    }
}

fn cmd_validate(args: &[String]) {
    let mut input_files: Vec<PathBuf> = Vec::new();
    let mut profiles_override: Option<Vec<String>> = None;
    let mut force_solved = false;
    let mut force_not_solved = false;
    let mut enable_common = false;
    let mut enable_quality = false;
    let mut silenced: Vec<String> = Vec::new();
    let mut format = "text";
    // Which SPARQL rules run when profile files are loaded: the files' queries (the default;
    // naming it makes their absence an error), ours, or ours with a comparison of the two.
    #[cfg(feature = "sparql")]
    let mut sparql_mode: Option<&str> = None;
    let mut builtin_sparql = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--profiles" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --profiles requires an argument");
                    usage();
                }
                profiles_override = Some(args[i].split(',').map(str::to_string).collect());
            }
            "--solved" => {
                force_solved = true;
            }
            "--not-solved" => {
                force_not_solved = true;
            }
            "--common" => {
                enable_common = true;
            }
            "--quality" => {
                enable_quality = true;
            }
            #[cfg(feature = "sparql")]
            "--sparql" | "--sparql=files" => {
                sparql_mode = Some("files");
                builtin_sparql = false;
            }
            "--sparql=builtin" => {
                #[cfg(feature = "sparql")]
                {
                    sparql_mode = None;
                }
                builtin_sparql = true;
            }
            #[cfg(feature = "sparql")]
            "--sparql=both" => {
                sparql_mode = Some("both");
                builtin_sparql = true;
            }
            "--silence" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --silence requires an argument");
                    usage();
                }
                silenced.extend(args[i].split(',').map(str::to_string));
            }
            "--format" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --format requires an argument");
                    usage();
                }
                format = match args[i].as_str() {
                    "json" => "json",
                    "text" => "text",
                    "sarif" => "sarif",
                    other => {
                        eprintln!(
                            "error: unknown format '{other}', expected 'text', 'json' or 'sarif'"
                        );
                        usage();
                    }
                };
            }
            arg if !arg.starts_with('-') => {
                input_files.push(PathBuf::from(arg));
            }
            unknown => {
                eprintln!("error: unknown flag: {unknown}");
                usage();
            }
        }
        i += 1;
    }

    if input_files.is_empty() {
        eprintln!("error: at least one input file is required");
        usage();
    }

    // Decode each file separately (in parallel) to enable per-profile pre-merge validation.
    let paths: Vec<&std::path::Path> = input_files.iter().map(PathBuf::as_path).collect();
    let datasets = or_die(decode_files(&paths), "error decoding input");
    warn_unknown(&datasets, "not validated");

    let solved_override = if force_solved {
        Some(true)
    } else if force_not_solved {
        Some(false)
    } else {
        None
    };
    let mut cfg = cimvalidation::combined_config(
        &datasets,
        profiles_override,
        solved_override,
        enable_common,
        enable_quality,
        silenced,
    );
    cfg.builtin_sparql = builtin_sparql;

    #[cfg(feature = "sparql")]
    let queried = match sparql_mode {
        Some("both") => Some(run_sparql_shapes(&datasets, &cfg)),
        Some(_) if !cimvalidation::sparql_shapes::any_loaded() => no_profile_files(),
        _ => None,
    };

    // Two-phase validation: per-file local checks in parallel, then crossprofile checks
    // on the merged dataset, with rule silencing applied.
    let violations = cimvalidation::validate_files(datasets, &cfg);

    #[cfg(feature = "sparql")]
    if let Some((ids, found)) = queried {
        let queried_rule = |v: &&cimvalidation::Violation| ids.contains(v.rule_id.as_str());
        report_differences(violations.iter().filter(queried_rule), found.iter());
    }

    if format == "sarif" {
        let log = sarif::render(&violations, &input_files);
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        or_die(
            serde_json::to_writer_pretty(&mut out, &log),
            "error writing SARIF",
        );
        or_die(
            std::io::Write::write_all(&mut out, b"\n"),
            "error writing SARIF",
        );
    } else if format == "json" {
        let arr: Vec<serde_json::Value> = violations
            .iter()
            .map(|v| {
                serde_json::json!({
                    "object_id": v.object_id,
                    "rule_id":   v.rule_id,
                    "name":      v.name,
                    "class":     v.class,
                    "property":  v.property,
                    "message":   v.message,
                    "severity":  v.severity,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&arr).unwrap());
    } else if violations.is_empty() {
        println!("No violations found.");
    } else {
        for v in &violations {
            println!(
                "[{}] {} — {} ({})",
                v.severity, v.rule_id, v.message, v.object_id
            );
        }
        // sh:Info is advisory and does not fail the run. NC leans on it
        // heavily — 842 occurrences against CGMES's 7, nearly all of them the
        // sh:closed "property not in profile" rule — so treating every finding
        // as a failure would fail almost every real NC dataset.
        let failures = violations
            .iter()
            .filter(|v| v.severity != "sh:Info")
            .count();
        let advisory = violations.len() - failures;
        if advisory > 0 {
            eprintln!("{failures} violation(s), {advisory} advisory (sh:Info).");
        } else {
            eprintln!("{failures} violation(s) found.");
        }
        if failures > 0 {
            process::exit(2);
        }
    }
}

/// `--sparql` without the files it reads the queries from.
#[cfg(feature = "sparql")]
fn no_profile_files() -> ! {
    eprintln!(
        "error: --sparql reads the queries from ENTSO-E's profile files; set \
         CIMOXIDE_PROFILES to their directories (e.g. CGMES-AP:NC-AP)"
    );
    process::exit(1);
}

/// Run the profiles' SPARQL constraints, read from `CIMOXIDE_PROFILES`: the rule ids they
/// cover, and what they found.
#[cfg(feature = "sparql")]
fn run_sparql_shapes(
    datasets: &[cimmodel::CimDataset],
    cfg: &cimvalidation::Config,
) -> (
    std::collections::HashSet<String>,
    Vec<cimvalidation::Violation>,
) {
    use cimvalidation::sparql_shapes;
    let rules = match sparql_shapes::from_env() {
        Some(Ok(rules)) => rules,
        Some(Err(e)) => {
            eprintln!("error: reading the SPARQL constraints: {e}");
            process::exit(1);
        }
        None => no_profile_files(),
    };
    for (rule, why) in &rules.skipped {
        eprintln!("warning: SPARQL constraint {rule} not run: {why}");
    }
    let report = sparql_shapes::validate_files(datasets, cfg, &rules);
    for (rule, error) in &report.failed {
        eprintln!("warning: SPARQL constraint {rule} failed: {error}");
    }
    let ids = rules
        .rules
        .iter()
        .map(|r| r.constraint.rule_id.clone())
        .collect();
    (ids, report.violations.into_iter().map(|(_, v)| v).collect())
}

/// `--sparql=both`: where the hand-written rules and the profiles' queries disagree, on
/// stderr.
#[cfg(feature = "sparql")]
fn report_differences<'a>(
    hand: impl Iterator<Item = &'a cimvalidation::Violation>,
    queried: impl Iterator<Item = &'a cimvalidation::Violation>,
) {
    use std::collections::BTreeSet;
    let key = |v: &cimvalidation::Violation| (v.rule_id.clone(), v.object_id.clone());
    let hand: BTreeSet<(String, String)> = hand.map(key).collect();
    let queried: BTreeSet<(String, String)> = queried.map(key).collect();
    let (only_hand, only_query): (Vec<_>, Vec<_>) = (
        hand.difference(&queried).collect(),
        queried.difference(&hand).collect(),
    );
    for (rule, object) in &only_hand {
        eprintln!("differs: {rule} ({object}): found by the hand-written rule only");
    }
    for (rule, object) in &only_query {
        eprintln!("differs: {rule} ({object}): found by the profile's query only");
    }
    eprintln!(
        "{} finding(s) where the hand-written rules and the profiles' queries differ.",
        only_hand.len() + only_query.len()
    );
}

/// `cimox query` — run a SPARQL query over the merged input files.
#[cfg(feature = "sparql")]
fn cmd_query(args: &[String]) {
    use cimsparql::format::Format;

    let mut query: Option<String> = None;
    let mut query_file: Option<PathBuf> = None;
    let mut format = Format::Text;
    let mut input_files: Vec<PathBuf> = Vec::new();

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--query" | "-q" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --query requires an argument");
                    usage();
                }
                query = Some(args[i].clone());
            }
            "--file" | "-f" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --file requires an argument");
                    usage();
                }
                query_file = Some(PathBuf::from(&args[i]));
            }
            "--format" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --format requires an argument");
                    usage();
                }
                format = match Format::parse(&args[i]) {
                    Some(f) => f,
                    None => {
                        eprintln!(
                            "error: unknown format: {} (want text|json|csv|tsv)",
                            args[i]
                        );
                        process::exit(1);
                    }
                };
            }
            arg if !arg.starts_with('-') => input_files.push(PathBuf::from(arg)),
            unknown => {
                eprintln!("error: unknown flag: {unknown}");
                usage();
            }
        }
        i += 1;
    }

    let sparql = match (query, query_file) {
        (Some(_), Some(_)) => {
            eprintln!("error: pass either --query or --file, not both");
            process::exit(1);
        }
        (Some(q), None) => q,
        (None, Some(path)) => or_die(std::fs::read_to_string(&path), "error reading query file"),
        (None, None) => {
            eprintln!("error: a query is required (--query or --file)");
            usage();
        }
    };

    if input_files.is_empty() {
        eprintln!("error: at least one input file is required");
        usage();
    }

    let paths: Vec<&std::path::Path> = input_files.iter().map(PathBuf::as_path).collect();
    let dataset = or_die(decode_files(&paths).map(merged), "error decoding input");
    let store = or_die(
        cimsparql::CimStore::from_dataset(&dataset),
        "error building RDF graph",
    );
    let results = or_die(store.query(&sparql), "query failed");

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    or_die(
        cimsparql::format::write(results, format, &mut out),
        "error writing results",
    );
}
