//! Importers from other power-grid formats into CGMES 3.0: MATPOWER cases
//! ([`matpower`]), UCTE-DEF files ([`ucte()`]), PSS/E power flow data ([`psse()`])
//! PowerFactory's DGS files ([`dgs()`]), PowSyBl's IIDM ([`iidm()`]) and pandapower's
//! networks ([`pandapower()`]), and from CGMES 2.4.15 ([`cgmes24()`]).
//!
//! A conversion takes a file's contents and gives the model's files as text,
//! EQ, SSH, TP and, where the source has them, SV, SC, GL, DL and DY, with what it
//! had to decide on the case's behalf as [`Converted::notes`]; [`read`] gives the
//! model's objects instead, without a detour through text. Nothing here
//! touches the filesystem, so the same code runs in the CLI, the language server
//! and in WebAssembly.
//!
//! The objects' mRIDs are v5 UUIDs of the case's name and each object's place
//! in it (`bus:14`, `branch:4-7:2`): converting a case again gives the same
//! mRIDs, so diagrams, difference models and edits made on one conversion
//! still apply to the next.
//!
//! ```
//! let text = "function mpc = two
//! mpc.version = '2';
//! mpc.baseMVA = 100;
//! mpc.bus = [1 3 0 0 0 0 1 1 0 110 1 1.1 0.9; 2 1 50 10 0 0 1 0.98 -2 110 1 1.1 0.9];
//! mpc.gen = [1 50 10 99 -99 1 100 1 100 0];
//! mpc.branch = [1 2 0.01 0.1 0.02 100 0 0 0 0 1 -360 360];
//! ";
//! let model = cimimport::matpower("two.m", text, &Default::default()).unwrap();
//! let names: Vec<&str> = model.files.iter().map(|(name, _)| name.as_str()).collect();
//! assert_eq!(names, ["two_EQ.xml", "two_SSH.xml", "two_TP.xml", "two_SV.xml"]);
//! ```

use cimmodel::CimDataset;
use cimmodel::convert::dataset_to_xml_for_profile;

pub mod build;
pub mod cgmes24;
pub mod dc;
pub mod dgs;
pub mod grid;
pub mod iidm;
pub mod matpower;
pub mod pandapower;
pub mod psse;
pub mod source;
pub mod ucte;
pub mod windings;

pub use cgmes24::Cgmes24Error;
pub use dgs::DgsError;
pub use iidm::IidmError;
pub use matpower::MatpowerError;
pub use pandapower::PandapowerError;
pub use psse::PsseError;
pub use source::{SourceData, SourceRecord};
pub use ucte::UcteError;

/// A converted model as its files.
#[derive(Clone, Debug)]
pub struct Converted {
    /// `(file name, RDF/XML)`, one per profile: EQ, SSH, TP and, from a
    /// source with a state, SV, as well as SC, GL, DL and DY where it has their data;
    /// from CGMES 2.4.15, those of the source.
    pub files: Vec<(String, String)>,
    /// What the conversion invented, assumed or left out, one sentence each.
    pub notes: Vec<String>,
    /// The mRIDs of the files' `FullModel`s, in the order of the files.
    pub models: Vec<String>,
    /// The values of what the notes say was left out, or written as something
    /// near it.
    pub source: SourceData,
}

/// A converted model as its objects, all profiles in one dataset: for a program
/// that goes on with them, and would only decode the files again.
#[derive(Clone)]
pub struct Model {
    /// As the files of [`Converted`] would decode, but that no object is marked
    /// as only described.
    pub ds: CimDataset,
    /// What the files' names start with.
    pub stem: String,
    /// The profiles the model has, by their codes: `EQ`.
    pub profiles: Vec<&'static str>,
    /// As [`Converted::notes`].
    pub notes: Vec<String>,
    /// As [`Converted::models`].
    pub models: Vec<String>,
    /// As [`Converted::source`].
    pub source: SourceData,
}

impl Model {
    /// The model's files, a `<stem>_<profile>.xml` for each profile.
    pub fn write(self) -> Result<Converted, Box<dyn std::error::Error>> {
        let files = self.profiles.iter().map(|code| {
            let xml = dataset_to_xml_for_profile(&self.ds, code)?;
            Ok((format!("{}_{code}.xml", self.stem), xml))
        });
        Ok(Converted {
            files: files.collect::<Result<_, Box<dyn std::error::Error>>>()?,
            notes: self.notes,
            models: self.models,
            source: self.source,
        })
    }
}

/// How a conversion builds the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// A breaker at each end of each branch, so that a branch can be switched
    /// and an out-of-service one shows as open. On by default.
    pub breakers: bool,
    /// Buses whose names differ only in a trailing section number, and which a
    /// branch joins, in one substation (`MASON CITY 0` to `MASON CITY 4`). On
    /// by default; a case without bus names is grouped by transformer only.
    pub name_grouping: bool,
    /// The headers' `Model.created` and `Model.scenarioTime`, as
    /// `2026-11-27T12:00:00Z`. Left out, a fixed placeholder, so that
    /// converting a case twice gives the same files.
    pub time: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            breakers: true,
            name_grouping: true,
            time: None,
        }
    }
}

/// Converts the MATPOWER case `text`, read from the file `file_name`, whose
/// stem names the model's files.
pub fn matpower(
    file_name: &str,
    text: &str,
    options: &Options,
) -> Result<Converted, MatpowerError> {
    let case = matpower::parse::parse(text)?;
    let model = matpower::map::convert(&case, stem(file_name), options)?;
    model
        .write()
        .map_err(|e| MatpowerError::Unsupported(format!("writing the model: {e}")))
}

/// Converts the UCTE-DEF file `bytes`, read from the file `file_name`, whose
/// stem names the model's files. Bytes, not text: UCTE files are Latin-1, and
/// their columns are counted in bytes.
pub fn ucte(file_name: &str, bytes: &[u8], options: &Options) -> Result<Converted, UcteError> {
    let file = ucte::parse::parse(bytes)?;
    let model = ucte::map::convert(&file, stem(file_name), options)?;
    model.write().map_err(|e| UcteError::Write(e.to_string()))
}

/// Converts the PSS/E power flow data `bytes`, read from the file `file_name`,
/// whose stem names the model's files. Bytes, not text: the names in them are
/// in whatever encoding the writer used. Whether they are `.raw` or `.rawx` is
/// told by the bytes too.
pub fn psse(file_name: &str, bytes: &[u8], options: &Options) -> Result<Converted, PsseError> {
    let case = psse::parse::parse(bytes)?;
    let model = psse::map::convert(&case, stem(file_name), options)?;
    model
        .write()
        .map_err(|e| PsseError::Unsupported(format!("writing the model: {e}")))
}

/// Converts the PowerFactory DGS file `bytes`, read from the file `file_name`,
/// whose stem names the model's files. Bytes, not text: older versions write
/// Latin-1.
pub fn dgs(file_name: &str, bytes: &[u8], options: &Options) -> Result<Converted, DgsError> {
    let file = dgs::parse::parse(bytes)?;
    let model = dgs::map::convert(&file, stem(file_name), options)?;
    model
        .write()
        .map_err(|e| DgsError::Unsupported(format!("writing the model: {e}")))
}

/// Converts the IIDM file `bytes`, PowSyBl's network model as XML, read from the
/// file `file_name`, whose stem names the model's files.
pub fn iidm(file_name: &str, bytes: &[u8], options: &Options) -> Result<Converted, IidmError> {
    let file = iidm::parse::parse(bytes)?;
    let model = iidm::map::convert(&file, stem(file_name), options)?;
    model
        .write()
        .map_err(|e| IidmError::Unsupported(format!("writing the model: {e}")))
}

/// Converts the pandapower network `bytes`, as pandapower's `to_json` writes it, read
/// from the file `file_name`, whose stem names the model's files.
pub fn pandapower(
    file_name: &str,
    bytes: &[u8],
    options: &Options,
) -> Result<Converted, PandapowerError> {
    let net = pandapower::parse::parse(bytes)?;
    let model = pandapower::map::convert(&net, stem(file_name), options)?;
    model
        .write()
        .map_err(|e| PandapowerError::Unsupported(format!("writing the model: {e}")))
}

/// Converts a CGMES 2.4.15 model set, `(file name, RDF/XML)` each, to CGMES
/// 3.0. A set, not a file: a limit's value goes from the EQ file to the SSH
/// file, and a boundary node's data comes from two. Files keep their names;
/// an EQ file's operation and short-circuit data get files of their own.
/// Dynamics files are left out.
///
/// Told by [`cimmodel::CimDataset::is_cgmes_2_4`], as the file name says
/// nothing: not one of the [`Format`]s.
pub fn cgmes24(files: &[(&str, &str)]) -> Result<Converted, Cgmes24Error> {
    match builds_cgmes_3() {
        true => cgmes24::convert(files),
        false => Err(Cgmes24Error::other_tables()),
    }
}

/// Whether the class tables in force are of CGMES 3.0, whose objects the converters make:
/// `CIMOXIDE_PROFILES` may have put those of 2.4.15 in their place.
fn builds_cgmes_3() -> bool {
    (cimmodel::registry::type_registry().by_type_name("BoundaryPoint")).is_some()
}

/// What an error says where [`builds_cgmes_3`] does not hold.
const OTHER_TABLES: &str = "converting makes CGMES 3.0, but the profiles loaded are those of \
                            another version: run it without CIMOXIDE_PROFILES";

/// The formats the converters read, by file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// A MATPOWER case, `.m`.
    Matpower,
    /// A UCTE-DEF file, `.uct`.
    Ucte,
    /// PSS/E power flow data, `.raw` or `.rawx`.
    Psse,
    /// A PowerFactory DGS file, `.dgs`.
    Dgs,
    /// A PowSyBl network, `.xiidm`, `.iidm` or `.jiidm`.
    Iidm,
    /// A pandapower network, `.json`, which other files are called too: see
    /// [`Format::told`].
    Pandapower,
}

impl Format {
    /// The format `file_name`'s extension names, if a converter reads it.
    pub fn of(file_name: &str) -> Option<Self> {
        let name = file_name.to_ascii_lowercase();
        if name.ends_with(".m") {
            Some(Self::Matpower)
        } else if name.ends_with(".uct") {
            Some(Self::Ucte)
        } else if name.ends_with(".raw") || name.ends_with(".rawx") {
            Some(Self::Psse)
        } else if name.ends_with(".dgs") {
            Some(Self::Dgs)
        } else if [".xiidm", ".iidm", ".jiidm"]
            .iter()
            .any(|e| name.ends_with(e))
        {
            Some(Self::Iidm)
        } else {
            None
        }
    }

    /// The format of the file `file_name` with the contents `bytes`: by its extension
    /// as [`Format::of`], or, of a `.json` file, by what is in it.
    pub fn told(file_name: &str, bytes: &[u8]) -> Option<Self> {
        Self::of(file_name).or_else(|| {
            let found = may_be(file_name) && pandapower::parse::is_pandapower(bytes);
            found.then_some(Self::Pandapower)
        })
    }

    /// `MATPOWER`, `UCTE-DEF`: how a front end names it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Matpower => "MATPOWER",
            Self::Ucte => "UCTE-DEF",
            Self::Psse => "PSS/E",
            Self::Dgs => "PowerFactory DGS",
            Self::Iidm => "IIDM",
            Self::Pandapower => "pandapower",
        }
    }
}

/// Whether `file_name`, a `.json` file, may be one that a converter reads, which only
/// what is in it tells ([`Format::told`]).
pub fn may_be(file_name: &str) -> bool {
    let name = file_name.to_ascii_lowercase();
    // What the converters and gridoxide write themselves.
    name.ends_with(".json") && !name.ends_with(".source.json") && !name.ends_with(".gridox.json")
}

/// Whether `file_name` names a file one of the converters reads. Of a `.json` file
/// that is not known by its name: [`may_be`].
pub fn convertible(file_name: &str) -> bool {
    Format::of(file_name).is_some()
}

/// Why [`convert`] failed.
#[derive(Debug)]
pub enum ConvertError {
    /// No format a converter reads, by the file's name or by what is in it.
    Unknown(String),
    /// A file that does not add to the other one, or not beside another.
    Added(String, String),
    /// A file that adds to another, without the other.
    Alone(String),
    /// The class tables loaded are not those of CGMES 3.0.
    OtherTables,
    Matpower(MatpowerError),
    Ucte(UcteError),
    Psse(PsseError),
    Dgs(DgsError),
    Iidm(IidmError),
    Pandapower(PandapowerError),
}

impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConvertError::Unknown(name) => write!(
                f,
                "{name} is no MATPOWER case (.m), UCTE-DEF file (.uct), PSS/E file (.raw), \
                 PowerFactory file (.dgs), IIDM file (.xiidm, .jiidm) or pandapower network \
                 (.json)"
            ),
            ConvertError::Added(added, to) => write!(
                f,
                "{added} cannot be added to {to}: a PSS/E power flow file (.raw) takes one file of \
                 sequence data (.seq) and one of dynamic data (.dyr)"
            ),
            ConvertError::Alone(name) => {
                let what = adding(name).map_or("data", |k| ADDING[k].1);
                write!(
                    f,
                    "{name} is {what}, which add to a PSS/E power flow file (.raw): name that file \
                     too"
                )
            }
            ConvertError::OtherTables => f.write_str(OTHER_TABLES),
            ConvertError::Matpower(e) => write!(f, "{e}"),
            ConvertError::Ucte(e) => write!(f, "{e}"),
            ConvertError::Psse(e) => write!(f, "{e}"),
            ConvertError::Dgs(e) => write!(f, "{e}"),
            ConvertError::Iidm(e) => write!(f, "{e}"),
            ConvertError::Pandapower(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ConvertError {}

/// Converts the file `bytes`, read from `file_name`, by the format its
/// extension names, or a `.json` file's contents: what a front end that takes any
/// convertible file calls.
pub fn convert(
    file_name: &str,
    bytes: &[u8],
    options: &Options,
) -> Result<Converted, ConvertError> {
    if !builds_cgmes_3() {
        return Err(ConvertError::OtherTables);
    }
    match Format::told(file_name, bytes) {
        // MATPOWER cases are ASCII; a stray byte in a comment costs only
        // that character.
        Some(Format::Matpower) => matpower(file_name, &String::from_utf8_lossy(bytes), options)
            .map_err(ConvertError::Matpower),
        Some(Format::Ucte) => ucte(file_name, bytes, options).map_err(ConvertError::Ucte),
        Some(Format::Psse) => psse(file_name, bytes, options).map_err(ConvertError::Psse),
        Some(Format::Dgs) => dgs(file_name, bytes, options).map_err(ConvertError::Dgs),
        Some(Format::Iidm) => iidm(file_name, bytes, options).map_err(ConvertError::Iidm),
        Some(Format::Pandapower) => {
            pandapower(file_name, bytes, options).map_err(ConvertError::Pandapower)
        }
        None => Err(ConvertError::Unknown(file_name.to_string())),
    }
}

/// As [`convert`], but gives the model's objects and writes no text.
pub fn read(file_name: &str, bytes: &[u8], options: &Options) -> Result<Model, ConvertError> {
    if !builds_cgmes_3() {
        return Err(ConvertError::OtherTables);
    }
    let stem = stem(file_name);
    match Format::told(file_name, bytes) {
        Some(Format::Matpower) => matpower::parse::parse(&String::from_utf8_lossy(bytes))
            .and_then(|case| matpower::map::convert(&case, stem, options))
            .map_err(ConvertError::Matpower),
        Some(Format::Ucte) => ucte::parse::parse(bytes)
            .and_then(|file| ucte::map::convert(&file, stem, options))
            .map_err(ConvertError::Ucte),
        Some(Format::Psse) => psse::parse::parse(bytes)
            .and_then(|case| psse::map::convert(&case, stem, options))
            .map_err(ConvertError::Psse),
        Some(Format::Dgs) => dgs::parse::parse(bytes)
            .and_then(|file| dgs::map::convert(&file, stem, options))
            .map_err(ConvertError::Dgs),
        Some(Format::Iidm) => iidm::parse::parse(bytes)
            .and_then(|file| iidm::map::convert(&file, stem, options))
            .map_err(ConvertError::Iidm),
        Some(Format::Pandapower) => pandapower::parse::parse(bytes)
            .and_then(|net| pandapower::map::convert(&net, stem, options))
            .map_err(ConvertError::Pandapower),
        None => Err(ConvertError::Unknown(file_name.to_string())),
    }
}

/// The kinds of files that add to another: their extension, and what they have.
const ADDING: [(&str, &str); 2] = [("seq", "sequence data"), ("dyr", "dynamic data")];

/// The files that add to `file_name` and mean nothing without it, of those that
/// `exist`: PSS/E's sequence and dynamic data, called as the power flow data are.
pub fn beside(file_name: &str, exist: impl Fn(&str) -> bool) -> Vec<String> {
    let Some((whole, _)) = file_name.rsplit_once('.').filter(|_| takes(file_name)) else {
        return Vec::new();
    };
    let of = |extension: &str| {
        let names = [extension.to_string(), extension.to_uppercase()];
        let mut names = names
            .map(|extension| format!("{whole}.{extension}"))
            .into_iter();
        names.find(|name| exist(name))
    };
    ADDING
        .iter()
        .filter_map(|(extension, _)| of(extension))
        .collect()
}

/// Whether there are files that add to one of `file_name`'s format.
fn takes(file_name: &str) -> bool {
    Format::of(file_name) == Some(Format::Psse)
}

/// Whether `file_name` names a file that adds to another ([`beside`]).
pub fn adds(file_name: &str) -> bool {
    adding(file_name).is_some()
}

/// Which of [`ADDING`] `file_name` names.
fn adding(file_name: &str) -> Option<usize> {
    let (_, extension) = file_name.rsplit_once('.')?;
    let of = |(name, _): &(&str, &str)| name.eq_ignore_ascii_case(extension);
    ADDING.iter().position(of)
}

/// `files` as models to convert: each with the files that add to it, by its
/// stem, or to the only one that takes any, whatever they are called.
pub fn gather(files: &[String]) -> Result<Vec<(String, Vec<String>)>, ConvertError> {
    let (added, files): (Vec<&String>, Vec<&String>) = files.iter().partition(|f| adds(f));
    let mut out: Vec<(String, Vec<String>)> =
        files.iter().map(|f| (f.to_string(), Vec::new())).collect();
    for name in added {
        let whole = |file: &str| file.rsplit_once('.').map(|(whole, _)| whole.to_lowercase());
        let of = out
            .iter()
            .position(|(file, _)| takes(file) && whole(file) == whole(name))
            .or_else(|| {
                let mut those = (0..out.len()).filter(|&i| takes(&out[i].0));
                those.next().filter(|_| those.next().is_none())
            });
        match of {
            Some(i) => out[i].1.push(name.clone()),
            None => return Err(ConvertError::Alone(name.clone())),
        }
    }
    Ok(out)
}

/// As [`read`], with the files `added` that add to it, `(file name, bytes)`
/// each: a PSS/E case's sequence and dynamic data. One that does not go with the
/// format, or a second of a kind, is refused.
pub fn read_with(
    file_name: &str,
    bytes: &[u8],
    added: &[(&str, &[u8])],
    options: &Options,
) -> Result<Model, ConvertError> {
    if added.is_empty() || !builds_cgmes_3() {
        return read(file_name, bytes, options);
    }
    let mut files: [Option<(&str, &[u8])>; ADDING.len()] = [None; ADDING.len()];
    for &(name, bytes) in added {
        let place = adding(name).filter(|&k| takes(file_name) && files[k].is_none());
        let place = place.ok_or_else(|| ConvertError::Added(name.into(), file_name.into()))?;
        files[place] = Some((name, bytes));
    }
    let [sequence, dynamics] = files;
    let model = || {
        let case = psse::parse::parse(bytes)?;
        let of = |name: &str, e| PsseError::Added(name.to_string(), Box::new(e));
        let read =
            |(name, bytes)| psse::sequence::parse(bytes, case.version).map_err(|e| of(name, e));
        let sequence = sequence.map(read).transpose()?;
        let read = |(name, bytes)| psse::dynamics::parse(bytes).map_err(|e| of(name, e));
        let dynamics = dynamics.map(read).transpose()?;
        let added = (sequence.as_ref(), dynamics.as_ref());
        psse::map::convert_with(&case, added, stem(file_name), options)
    };
    let mut model = model().map_err(ConvertError::Psse)?;
    let what = [
        "the negative and the zero sequence are those of",
        "the dynamic data are those of",
    ];
    let from = files.into_iter().zip(what);
    let from = from.filter_map(|(file, what)| Some(format!("{what} {}", base_name(file?.0))));
    model.notes.splice(..0, from);
    Ok(model)
}

/// As [`convert`], with the files `added` that add to it, as [`read_with`].
pub fn convert_with(
    file_name: &str,
    bytes: &[u8],
    added: &[(&str, &[u8])],
    options: &Options,
) -> Result<Converted, ConvertError> {
    if added.is_empty() {
        return convert(file_name, bytes, options);
    }
    let model = read_with(file_name, bytes, added, options)?;
    model
        .write()
        .map_err(|e| ConvertError::Psse(PsseError::Unsupported(format!("writing the model: {e}"))))
}

fn base_name(file_name: &str) -> &str {
    file_name.rsplit(['/', '\\']).next().unwrap_or(file_name)
}

/// `case14` for `dir/case14.m`.
fn stem(file_name: &str) -> &str {
    let base = base_name(file_name);
    base.rsplit_once('.').map_or(base, |(stem, _)| stem)
}
