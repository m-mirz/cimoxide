# cimoxide for VS Code

Language support for ENTSO-E **CGMES** and **Network Code (NC)** RDF/XML, powered by
[cimoxide](https://github.com/m-mirz/cimoxide).

- **Validation** — the CGMES and NC SHACL rules (shape tables plus the hand-written
  `sh:sparql` rules) as diagnostics, the same findings as `cimox validate`. A model is
  usually several files (EQ, SSH, SV, TP, …), so the unit of validation is a *model set*:
  every CIM XML file in the document's directory. Cross-profile findings appear on every
  file that writes the object.

  ![A finding on a MicroGrid file: its squiggle, its message and rule id on hover, and the Problems panel](https://github.com/user-attachments/assets/2b9ca5b0-3331-44a4-95fb-2846f532d841)
- **Choosing a model set** — *Choose model set files…* (in the *CIM Model* view's title, or
  the command palette), or *Use as CIM model set* on files selected in the Explorer, makes
  those files one model set, from any folders: an IGM with its boundary kept elsewhere, say,
  or some of a folder's files. They leave their folders' sets; the rest of each folder stays
  a set of its own. The status bar shows the set chosen; from there it can be changed, added
  to, or given up for folders again. The workspace remembers it, and chat reads it too.
- **Hover** — a class's definition from the ENTSO-E vocabulary, inheritance chain and
  profiles, an attribute's definition, type, multiplicity and profiles, an enumeration
  value's definition, and the class and name of the object an `rdf:resource` points to.

  ![Hover on a SynchronousMachine: its inheritance chain, ENTSO-E definition and profiles](https://github.com/user-attachments/assets/d0f57838-b8b8-46da-8f2e-9193b51b7a17)
- **Go to definition / find references** — follow `rdf:resource="#_…"` across the files
  of the model set.
- **Outline** — every object in the document, labelled by `IdentifiedObject.name`, with its
  class and containers (`Breaker · PP_Brussels › 110.0 › Bay 3`).
- **CIM Model** (in the Explorer) — the active document's model set as a tree: *Geographical*,
  regions down through substations, voltage levels, bays and equipment to terminals, limits and
  state variables; *Operational*, control and load areas; *Not contained*, what no container
  holds (base voltages, curves, …), by class; *By class*, every object. A region whose file is
  missing (an IGM without its boundary set) is listed by its mRID. Each node shows the number of
  findings below it, in the colour of the worst; the filter button keeps only those with findings.
  The search button finds any object of the set by name or mRID as you type, not only what the
  tree has loaded, and reveals it. Click to open where an object is written; *Show in grid* selects
  it in the grid view, inside its substation where it has one; *Referenced by…* lists what refers to
  it. The view is where the model is edited — *Fix…*, *Rename mRID…*, *Delete*, *Add…* — in files
  of any size. *Reveal in CIM Model* (editor context menu) selects the object at the
  cursor; `cimoxide.model.followCursor` does so as the cursor moves.

  ![The CIM Model view of MicroGrid, down through a substation and voltage level to a generator, with findings counts and equipment symbols](https://github.com/user-attachments/assets/f1760cf4-dcb3-45f8-bd86-5211a6c826cd)
- **Rename and delete** — *Rename Symbol* (F2) on an `rdf:ID`, `rdf:about` or `rdf:resource`, or
  *Rename mRID…* in the *CIM Model* view, renames the mRID in every file of the model set:
  definitions, descriptions, references and an `IdentifiedObject.mRID` that writes it. *Delete* in the view removes an object from every file with the
  references to it and its drawing in diagrams, or with everything it holds (a voltage level's bays, equipment, terminals, …):
  it asks first. Both change the files as written and nothing else.
- **Add an object** — *Add…* on an object in the *CIM Model* view: pick a class among those it can hold (equipment, bays and connectivity nodes in a voltage
  level; terminals, ends, limit sets on equipment, …) and a name. The object is written with a new
  UUID, its mRID, name and container, in the file whose profile carries it, after what the
  container already holds, with an empty element for its SSH part; its name is selected. Equipment
  added in a voltage level comes with its terminals, each on a new connectivity node (a transformer with
  its windings too, the second in the nearest other voltage level), so the drawing shows it. What else
  it needs shows as findings, which the quick fixes below complete.
- **Quick fixes** — on a finding that a field is missing (*Quick Fix…*, Ctrl+., or *Fix…* in the
  *CIM Model* view): add it, to the
  file whose profile carries it (an SSH attribute to the SSH file, wherever the finding shows), with
  a value to type over, which is selected: `false`, `0`, an enumeration's first value or the object's
  own mRID. A missing reference is offered with the five likeliest objects to name (*Add
  Terminal.ConnectivityNode: ConnectivityNode BUS_1 in PP_Brussels › 110.0*), or empty with the
  objects listed to choose from; a reference to nothing (`rdf:resource="#"`), which no finding
  reports, or to an object the set lacks, is offered the same. With several missing on one object,
  one fix adds them all.

  ![Quick fixes for an empty Terminal.ConnectivityNode, offering the five likeliest connectivity nodes](https://github.com/user-attachments/assets/fcb96f19-0655-44a4-a16b-0a46e1d39fba)
- **Completion** in an `rdf:resource` value: the objects of the set the reference can name, the
  likeliest first (linked to the object through its other references, then nearest in its
  containers), or an enumeration's values.
- **Completion** — after `<`: the attributes of the enclosing object's class (inherited ones
  included), or the classes of the document's namespace between objects.
- **Grid view** — *cimoxide: Show grid* (or the button in the editor title) draws the model
  set as substations, boundary points and the lines between them: as the set's Diagram Layout
  draws them, on its Geographical Locations, or laid out automatically as a schematic, every line
  horizontal, vertical or at 45°, routed round other substations, with lines that share a stretch
  (double circuits among them) drawn side by side. Substations are boxes in their highest voltage's
  colour; lines are wider the higher their voltage. Labels that would
  crowd a more important one are hidden until you zoom in (Shift with the wheel zooms faster, Ctrl and
  Shift slower); hover anything for its name and values. Select a substation for its voltage levels,
  equipment and findings, in a box over the drawing, and double-click it to see inside; double-click a
  line to open where it is written. The line below the drawing has the key to the colours, what the grid
  holds and its findings. Drag to pan, or pan with the middle or right button over anything. Findings are the
  *CIM Model* view's to show, not the drawing's.

  ![RealGrid's 4,875 substations as a schematic: lines along axes and diagonals, wider and brighter the higher their voltage, the 380 kV backbone standing out](https://github.com/user-attachments/assets/77361d59-15b2-4da6-acf3-5608f1413d20)
- **Detailed view** — the whole grid on one page with its substations drawn out (busbars, breakers,
  transformers, machines) and the lines between them, as control rooms show a grid; names and symbols
  appear as you zoom in. *Detailed* switches between that and a box for each substation. A diagram of the
  set's Diagram Layout is shown exactly as drawn, and starts detailed if it draws out more than one
  substation; of several diagrams, the one with the most substations opens first. With *Automatic*, which
  needs no diagram, each substation is its single-line diagram in a frame, and the lines run
  horizontally and vertically between the frames. Colours and values are the grid's (voltage levels, or
  the SV's state). Search finds anything drawn; select an object for its values and *Show inside*,
  double-click it to open where it is written.

  ![MicroGrid's diagram in detail: busbars, transformers, generators and loads of its substations, and the lines between them across the border](https://github.com/user-attachments/assets/979a7dc6-db04-4631-b531-8468b67b5747)
- **Auto layout** — tidies up the diagram or map picked, detailed or not: only the substations it has,
  about where it has them, laid out automatically with the lines between them. Inside a substation, its
  single-line diagram laid out automatically.
- **Inside a substation** — double-click a substation to see its single-line diagram: equipment in
  single-line symbols (after IEC 60617, as the CIM Model view's icons are), busbars, bays and
  connectivity nodes by voltage level, switches drawn open or closed, out-of-service equipment
  faded; as its Diagram Layout draws it, or laid out automatically. Names appear by importance as
  you zoom in: busbars, lines and transformers first, switches and nodes close up. Double-click a
  line to go to its other end, Escape to go back. The view follows each revalidation.

  ![Inside MicroGrid's PP_Brussels: its single-line diagram, voltage levels stacked from 380 kV down, with the SV's voltages and loadings beside each item](https://github.com/user-attachments/assets/7d35592e-361f-4fa3-992a-1183e3e82039)
- **State** — where the set has an SV file, *Colour by* switches between voltage levels (the
  default) and the SV's state: voltages within 5 % of nominal and lines loaded below 80 % of their
  PATL in green, then amber, then red. *Values* shows the voltages, loadings and flows beside what
  they describe: only those needing attention (the default), all, or none; arrows show which way
  active power flows.
- **Arrange a drawing** — *Edit layout*, on the grid and inside a substation: drag what is drawn, and
  its wires and lines follow. In the detailed view, dragging a frame moves the whole substation, and
  Shift with a drag or click selects several items to move together. *Save* writes what was moved into the
  diagram shown and leaves the rest of it as it was; an automatic layout or a map is saved with *Save as
  diagram*, as a new one, into a new DL file if the set has none. What the grid holds is edited in the *CIM Model* view: what is added or
  deleted there shows in the drawing after the next validation.

- **Converting to CGMES 3.0** — *Convert to CGMES 3.0* on a MATPOWER case (`.m`), UCTE-DEF file (`.uct`),
  PSS/E file (`.raw`, `.rawx`), PowerFactory DGS file (`.dgs`) or PowSyBl IIDM file (`.xiidm`, `.iidm`, `.jiidm`) in the Explorer, or from the command
  palette, writes it as a model set into a folder beside it, named after it. On a file of a
  CGMES 2.4.15 set it converts the whole set, as does the quick fix on the warning at the top of its files, into a folder
  whose name ends in `-cgmes3` (`cgmes3` inside it, if the set is the workspace's own folder). Existing
  files are replaced only after asking. A pandapower network (`.json`) is converted from the command palette only, as
  most files of that kind are no grids: the one in the active editor, or else one to pick. A PSS/E file's sequence data (`.seq`) and dynamic data (`.dyr`) go into its model: those
  selected with it, or else those beside it by the same name. What the conversion assumed or left out is listed in the output
  channel *cimoxide conversions* (*Show notes*).
- **Chat** — an MCP server, `cimmcp`, offered to chat (Copilot agent mode): ask about the
  model sets of the workspace. Its tools list the model sets, summarise one (headers, object
  counts), find objects by class, name or attribute value, show an object with its references
  resolved, validate, list objects that several files define or type differently, run SPARQL
  and describe a CIM class. Three write: *export* a profile or the whole set as RDF/XML (or
  JSON), *edit* (update, copy, create and delete objects, written as export writes), and
  *convert* a MATPOWER case (`.m`), UCTE-DEF file (`.uct`), PSS/E file
  (`.raw`, `.rawx`), PowerFactory DGS file (`.dgs`), IIDM file (`.xiidm`, `.jiidm`), pandapower network (`.json`) or CGMES 2.4.15 set to CGMES 3.0, into a directory of its
  own that the other tools then read as a model set. They write inside the workspace, over an
  existing file only when told to, and never into a model set's own files. Asked about no set
  in particular, the tools read the model set chosen, if any. Turn it off with
  `cimoxide.mcp.enabled`.

**Files over 50 MB** (a large EQ file): VS Code does not pass them to extensions, so their editor
has no hover, completion, quick fixes or rename; a notice says so when one opens. Their model set is
still validated, and the *CIM Model* view browses, fixes (*Fix…*), renames, deletes and adds in
them as in any other, as does saving a layout in the grid view: their edits are computed from the files on
disk and written straight to them, which VS Code cannot undo.

**Edits are saved**: whatever the extension changes (a rename, a quick fix, an addition or deletion, a
layout) is written to disk at once, in every file it touches, together with any changes of yours not yet
saved there. Files of up to 50 MB can still be undone in their editor; otherwise, go back with your
version control.

**CIM XML**: CGMES and NC files open as their own language, *CIM XML*, highlighted as XML, so
extensions for XML in general (schema validation, formatting, …) leave them alone. They are `.xml`
like any other, so each XML file is looked at as it opens and switched if it names a CIM namespace:
it shows as XML for a moment first. Set one back to XML with *Change Language Mode*, or turn
`cimoxide.claimFiles` off; to have files open as CIM XML straight away, assign them by path with
`files.associations` (`"**/models/**/*.xml": "cimxml"`).

Validation runs when a document is opened and saved, and when a file of a model set changes on
disk (another tool, a checkout, a file over 50 MB, which VS Code does not hand to extensions);
turn on `cimoxide.validation.onType` to also run it while typing.

## Settings

| Setting | |
|---|---|
| `cimoxide.validation.common` | common cross-profile checks (`--common`) |
| `cimoxide.validation.quality` | modelling-quality checks (`--quality`) |
| `cimoxide.validation.silence` | rule ids not to report |
| `cimoxide.validation.builtinSparql` | with `schema.profileDirs`: check the SPARQL rules with the built-in versions, faster than the files' queries |
| `cimoxide.validation.onType` | revalidate while typing |
| `cimoxide.schema.profileDirs` | load the class and shape tables at runtime from ENTSO-E's profile files instead of the built-in ones |
| `cimoxide.server.path` | use another `cimlsp` binary |
| `cimoxide.claimFiles` | open CGMES and NC files as *CIM XML*, not XML |
| `cimoxide.model.followCursor` | select the object at the cursor in the *CIM Model* view |
| `cimoxide.mcp.enabled` | offer the `cimmcp` MCP server to chat |
| `cimoxide.mcp.path` | use another `cimmcp` binary |

The language server, `cimlsp`, and the MCP server, `cimmcp`, are bundled for Linux (x64),
macOS (Apple silicon) and Windows (x64). They speak LSP and MCP over stdio, so other
editors and chat clients can use them too — e.g. `claude mcp add cimoxide -- cimmcp --dir .`
for Claude Code. The extension needs VS Code 1.101 or later.
