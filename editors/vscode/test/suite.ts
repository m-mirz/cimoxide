// Smoke tests in a running VS Code (test/run.js): the extension as a user
// meets it — the server's requests through the client, the model tree as the
// view asks for it, code actions and rename through VS Code's own commands,
// the grid panel. What the server's own tests cannot see: how the client
// sends a request, where VS Code loads an icon from, what a webview gets.

import * as assert from "assert";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import {
  CodeAction,
  commands,
  Diagnostic,
  extensions,
  languages,
  Position,
  Range,
  TabInputWebview,
  TextDocument,
  Uri,
  window,
  workspace,
  WorkspaceEdit,
} from "vscode";
import type { Api } from "../src/extension";
import type { Entry } from "../src/modelTree";

const data = process.env.CIMOXIDE_TEST_DATA as string;

/** The set's file whose name has `part`. */
function file(part: string): Uri {
  const name = fs.readdirSync(data).find((f) => f.includes(part));
  assert.ok(name, `no file with ${part} in ${data}`);
  return Uri.file(path.join(data, name));
}

/** `f`'s first defined answer, asked every 250 ms for at most `ms`. */
async function until<T>(what: string, f: () => Promise<T | undefined> | T | undefined, ms = 60000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await f();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

/** The position of the start tag of the element before the line holding `text`, on its `rdf:ID` value. */
function idBefore(doc: TextDocument, text: string): Position {
  const at = doc.getText().indexOf(text);
  assert.ok(at >= 0, `no ${text}`);
  for (let line = doc.positionAt(at).line; line >= 0; line--) {
    const l = doc.lineAt(line).text;
    const id = l.indexOf('rdf:ID="');
    if (id >= 0) return new Position(line, id + 'rdf:ID="'.length + 1);
  }
  throw new Error(`no rdf:ID before ${text}`);
}

const tests: [string, () => Promise<void>][] = [];
const test = (name: string, f: () => Promise<void>) => tests.push([name, f]);

let api: Api;
let eq: Uri;

test("activates, validates the set and lists it in the tree", async () => {
  eq = file("_BE_EQ_");
  await window.showTextDocument(eq);
  api = (await extensions.getExtension("m-mirz.cimoxide")?.activate()) as Api;
  const sections = await until("the tree's sections", async () => {
    const s = await api.modelTree.getChildren();
    return s.length ? s : undefined;
  });
  assert.deepStrictEqual(sections.map((s) => s.label), ["Geographical", "Operational", "Not contained", "By class"]);
});

test("a CIM file opens as CIM XML, highlighted as XML; another XML file stays XML", async () => {
  await until("the EQ file as CIM XML", () =>
    workspace.textDocuments.find((d) => d.uri.toString() === eq.toString() && d.languageId === "cimxml"));
  const grammar = (extensions.getExtension("m-mirz.cimoxide")?.packageJSON.contributes.grammars ?? [])
    .find((g: { language: string }) => g.language === "cimxml");
  const root = extensions.getExtension("m-mirz.cimoxide")?.extensionPath as string;
  const rules = JSON.parse(fs.readFileSync(path.join(root, grammar.path), "utf8"));
  assert.deepStrictEqual(rules.patterns, [{ include: "text.xml" }]);
  const plain = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "cimoxide-plain-")), "plain.xml");
  fs.writeFileSync(plain, '<?xml version="1.0"?>\n<project><name>not CIM</name></project>\n');
  const doc = await workspace.openTextDocument(Uri.file(plain));
  await new Promise((r) => setTimeout(r, 1000));
  assert.strictEqual(doc.languageId, "xml");
  assert.ok(!doc.isClosed, "the plain file was switched");
});

test("the tree's equipment icons are files in the extension", async () => {
  const byClass = (await api.modelTree.getChildren()).find((s) => s.label === "By class") as Entry;
  const lines = (await api.modelTree.getChildren(byClass)).find((g) => g.label === "ACLineSegment");
  assert.ok(lines, "no ACLineSegment group");
  const icon = api.modelTree.getTreeItem(lines).iconPath as { light: Uri; dark: Uri };
  const root = extensions.getExtension("m-mirz.cimoxide")?.extensionPath as string;
  for (const u of [icon.light, icon.dark]) {
    assert.ok(u.fsPath.startsWith(root), `${u.fsPath} is not in the extension, where VS Code loads icons from`);
    assert.ok(fs.existsSync(u.fsPath), `${u.fsPath} missing`);
  }
});

type Hit = { id: string; label: string; class: string; place: string };

test("deleting is the tree's: it reaches every file; the editor offers none", async () => {
  const doc = await workspace.openTextDocument(eq);
  const at = idBefore(doc, "<cim:IdentifiedObject.name>110.0<");
  const actions = await commands.executeCommand<CodeAction[]>("vscode.executeCodeActionProvider", eq, new Range(at, at));
  assert.ok(!actions.some((a) => /^(Delete|Add…)/.test(a.title)), actions.map((a) => a.title).join(" | "));
  const vl = (await api.request<Hit[]>("cimoxide/search", { uri: eq.toString(), query: "110.0" }))
    .find((h) => h.class === "VoltageLevel" && h.place === "PP_Brussels");
  assert.ok(vl, "no 110 kV level in PP_Brussels");
  const del = await api.request<{ edit: { changes: Record<string, unknown[]> } }>("cimoxide/delete", { uri: eq.toString(), id: vl.id, dependents: true });
  const reached = Object.keys(del.edit.changes).length;
  assert.ok(reached >= 3, `the deletion reaches ${reached} file(s)`);
});

test("Referenced by lists what refers to an object", async () => {
  const tr = (await api.request<Hit[]>("cimoxide/search", { uri: eq.toString(), query: "BE-TR2_1" })).find((h) => h.class === "PowerTransformer");
  assert.ok(tr);
  const refs = await api.request<(Hit & { key: string })[]>("cimoxide/referrers", { uri: eq.toString(), id: tr.id });
  const classes = new Set(refs.map((r) => r.class));
  assert.ok(classes.has("Terminal") && classes.has("PowerTransformerEnd"), refs.map((r) => `${r.class} ${r.key}`).join(", "));
});

test("a reference to nothing gets the likeliest objects to name, from the tree and in the editor", async () => {
  const doc = await workspace.openTextDocument(eq);
  const text = doc.getText();
  const field = '<cim:Terminal.ConnectivityNode rdf:resource="#';
  const start = text.indexOf(field) + field.length;
  const end = text.indexOf('"', start);
  const at = doc.positionAt(start);
  const terminal = idBefore(doc, text.slice(text.indexOf(field), text.indexOf(field) + 10));
  const id = doc.lineAt(terminal.line).text.match(/rdf:ID="([^"]+)"/)?.[1];
  assert.ok(id);
  const blank = new WorkspaceEdit();
  blank.delete(eq, new Range(at, doc.positionAt(end)));
  assert.ok(await workspace.applyEdit(blank));
  await doc.save();
  const fixes = await until("the tree's fixes for the emptied reference", async () => {
    const f = await api.request<{ title: string }[]>("cimoxide/fixes", { uri: eq.toString(), id });
    return f.some((x) => x.title.startsWith("Set Terminal.ConnectivityNode to ConnectivityNode")) ? f : undefined;
  });
  assert.ok(fixes.length >= 1);
  const actions = await commands.executeCommand<CodeAction[]>("vscode.executeCodeActionProvider", eq, new Range(at, at));
  assert.ok(actions.some((a) => a.title.startsWith("Set Terminal.ConnectivityNode to ConnectivityNode")), actions.map((a) => a.title).join(" | "));
});

test("a file changed on disk, unopened, is revalidated", async () => {
  const nl = file("_NL_EQ_");
  assert.ok(!workspace.textDocuments.some((d) => d.uri.toString() === nl.toString()), "the NL file is open");
  const text = fs.readFileSync(nl.fsPath, "utf8");
  const at = text.indexOf("<cim:ACLineSegment.r>");
  const start = text.lastIndexOf("\n", at);
  fs.writeFileSync(nl.fsPath, text.slice(0, start) + text.slice(text.indexOf("\n", at)));
  const code = (d: Diagnostic) => (typeof d.code === "object" ? d.code.value : d.code);
  await until("the finding on the file changed on disk", () =>
    languages.getDiagnostics(nl).find((d) => code(d) === "eq:ACLineSegment.r-cardinality"));
});

test("a quick fix adds a missing field and selects its value", async () => {
  const doc = await workspace.openTextDocument(eq);
  const r = doc.getText().indexOf("<cim:ACLineSegment.r>");
  const line = doc.positionAt(r).line;
  const cut = new WorkspaceEdit();
  cut.delete(eq, new Range(line, 0, line + 1, 0));
  assert.ok(await workspace.applyEdit(cut));
  await doc.save();
  const code = (d: Diagnostic) => (typeof d.code === "object" ? d.code.value : d.code);
  const finding = await until("the missing field's finding", () =>
    languages.getDiagnostics(eq).find((d) => code(d) === "eq:ACLineSegment.r-cardinality"));
  const actions = await commands.executeCommand<CodeAction[]>("vscode.executeCodeActionProvider", eq, finding.range);
  const fix = actions.find((a) => a.title === "Add ACLineSegment.r");
  assert.ok(fix?.edit && fix.command, actions.map((a) => a.title).join(" | "));
  assert.ok(await workspace.applyEdit(fix.edit));
  assert.ok(doc.getText().includes("<cim:ACLineSegment.r>0</cim:ACLineSegment.r>"));
  await commands.executeCommand(fix.command.command, ...(fix.command.arguments ?? []));
  const editor = window.activeTextEditor;
  assert.strictEqual(editor && editor.document.getText(editor.selection), "0");
  assert.ok(!doc.isDirty && fs.readFileSync(eq.fsPath, "utf8").includes("<cim:ACLineSegment.r>0</cim:ACLineSegment.r>"), "the fix saved");
});

test("the tree's fixes and rename come from the server, for files of any size", async () => {
  // A line of the NL file, changed on disk earlier, lacks its r: its fixes.
  const nl = file("_NL_EQ_");
  const code = (d: Diagnostic) => (typeof d.code === "object" ? d.code.value : d.code);
  const finding = languages.getDiagnostics(nl).find((d) => code(d) === "eq:ACLineSegment.r-cardinality");
  // The object, as the message names it: VS Code keeps a diagnostic's data from extensions.
  const id = (finding?.message.match(/\(ACLineSegment (\S+)\)/) ?? [])[1];
  assert.ok(id, "no finding on the NL file's line");
  const fixes = await api.request<{ title: string }[]>("cimoxide/fixes", { uri: nl.toString(), id });
  assert.ok(fixes.some((f) => f.title === "Add ACLineSegment.r"), fixes.map((f) => f.title).join(" | "));
  const renamed = await api.request<{ changes: Record<string, unknown[]> }>("cimoxide/rename", { uri: nl.toString(), id, newName: "_renamed" });
  assert.ok(Object.keys(renamed.changes).length >= 2, Object.keys(renamed.changes).join(", "));
});

test("search finds any object of the set, and the tree reaches it", async () => {
  const hits = await api.request<{ id: string; label: string; class: string; place: string }[]>(
    "cimoxide/search", { uri: eq.toString(), query: "be-tr2" });
  assert.ok(hits.length >= 3 && hits.every((h) => h.label.toLowerCase().includes("be-tr2")), hits.map((h) => h.label).join(", "));
  const transformer = hits.find((h) => h.class === "PowerTransformer");
  assert.strictEqual(transformer?.place, "PP_Brussels");
  const at = await api.modelTree.locateId(transformer.id);
  assert.strictEqual(at?.key, `c/${transformer.id}`);
});

test("rename changes an mRID in every file that names it", async () => {
  const doc = await workspace.openTextDocument(eq);
  const at = idBefore(doc, "<cim:IdentifiedObject.name>BE-Line_1<");
  const edit = await commands.executeCommand<WorkspaceEdit>("vscode.executeDocumentRenameProvider", eq, at, "_renamed-line");
  const files = edit.entries().map(([u]) => path.basename(u.fsPath));
  assert.ok(files.length >= 4, files.join(", "));
  // Made, as VS Code then does, it is saved, and no longer waits for a change like it; and back.
  const id = doc.lineAt(at.line).text.match(/rdf:ID="([^"]+)"/)?.[1];
  assert.ok(id);
  const written = (name: string) => edit.entries().every(([u]) => fs.readFileSync(u.fsPath, "utf8").includes(name));
  assert.ok(await workspace.applyEdit(edit));
  await until("the rename on disk", async () => written("_renamed-line"));
  const back = await commands.executeCommand<WorkspaceEdit>("vscode.executeDocumentRenameProvider", eq, at, id);
  assert.ok(await workspace.applyEdit(back));
  await until("the first name on disk again", async () => written(id));
});

/** A server's workspace edit of plain changes, applied. */
async function applyChanges(edit: { changes: Record<string, { range: { start: { line: number; character: number }; end: { line: number; character: number } }; newText: string }[]> }): Promise<void> {
  const we = new WorkspaceEdit();
  for (const [uri, edits] of Object.entries(edit.changes)) {
    for (const e of edits) {
      we.replace(Uri.parse(uri), new Range(e.range.start.line, e.range.start.character, e.range.end.line, e.range.end.character), e.newText);
    }
  }
  assert.ok(await workspace.applyEdit(we), "the edit applied");
}

test("a substation's layout is saved as a diagram, through the server", async () => {
  const anvers = (await api.request<Hit[]>("cimoxide/search", { uri: eq.toString(), query: "Anvers" })).find((h) => h.class === "Substation");
  assert.ok(anvers, "no substation Anvers");
  const inside = await api.request<{ auto: unknown }>("cimoxide/substation", { uri: eq.toString(), id: anvers.id });
  const saved = await api.request<{ edit: Parameters<typeof applyChanges>[0]; id: string }>("cimoxide/diagram", {
    uri: eq.toString(), substation: anvers.id, layout: inside.auto, name: "Anvers single-line",
  });
  assert.ok(Object.keys(saved.edit.changes).every((u) => u.includes("_DL_")), "into the set's DL file");
  assert.ok(saved.id.startsWith("_"));
});

test("what is moved on the grid is written into its diagram, or as a new one, through the server", async () => {
  type Edit = { changes: Record<string, { newText: string }[]> };
  const uri = eq.toString();
  const grid = await api.request<{ pages: Record<string, unknown> }>("cimoxide/grid", { uri });
  const id = Object.keys(grid.pages).find((p) => p.startsWith("dl:"));
  assert.ok(id, "no diagram drawn as it is");
  const page = await api.request<{ items: { id?: string; object?: string; points: [number, number][] }[] }>("cimoxide/page", { uri, id });
  const it = page.items.find((i) => i.object && i.id && i.points.length === 1);
  assert.ok(it, "nothing to move");
  const [x, y] = it.points[0];
  const moved = await api.request<{ edit: Edit }>("cimoxide/changeDiagram", { uri, diagram: id.slice(3), moved: [[it.object, [[x + 5, y]]]], added: [] });
  assert.deepStrictEqual(Object.values(moved.edit.changes).map((es) => es.length), [1], "its x alone");
  const made = await api.request<{ edit: Edit; id: string }>("cimoxide/newDiagram", { uri, name: "Mine", objects: [[it.id, "It", it.points]] });
  assert.ok(Object.values(made.edit.changes)[0][0].newText.includes("Mine") && made.id.startsWith("_"));
});

test("the grid comes with the state the set's SV publishes", async () => {
  type State = { nodes: Record<string, { min: number; max: number }>; flows: Record<string, { ends: unknown[] }> };
  const grid = await api.request<{ nodes: { id: string; label: string }[]; state: State | null }>("cimoxide/grid", { uri: eq.toString() });
  assert.ok(grid.state, "MicroGrid has an SV");
  const anvers = grid.nodes.find((n) => n.label === "Anvers");
  assert.ok(anvers && grid.state.nodes[anvers.id], JSON.stringify(Object.keys(grid.state.nodes)));
  assert.ok(Object.values(grid.state.flows).some((f) => f.ends.length === 2), "a branch's two ends");
});

test("Show grid opens its panel", async () => {
  await commands.executeCommand("cimoxide.showGrid", eq);
  await until("the grid panel", () =>
    window.tabGroups.all.flatMap((g) => g.tabs).find((t) => t.input instanceof TabInputWebview && t.label.startsWith("Grid:")));
});

test("a file over 50 MB, which VS Code keeps from the server, takes edits one after another", async () => {
  // NL's EQ file, padded past VS Code's limit for passing documents to extensions.
  await commands.executeCommand("workbench.action.closeAllEditors");
  const nl = file("_NL_EQ_");
  const text = fs.readFileSync(nl.fsPath, "utf8");
  const end = text.lastIndexOf("</rdf:RDF>");
  const pad = `<!-- ${"padding ".repeat(Math.ceil((51 * 1024 * 1024) / 8))} -->\n`;
  fs.writeFileSync(nl.fsPath, text.slice(0, end) + pad + text.slice(end));
  assert.ok(fs.statSync(nl.fsPath).size > 50 * 1024 * 1024);
  type Inside = { groups: { id: string }[]; items: { id: string; class: string }[] };
  const amsterdam = await until("PP_Amsterdam, revalidated", async () =>
    (await api.request<Hit[]>("cimoxide/search", { uri: nl.toString(), query: "PP_Amsterdam" })).find((h) => h.class === "Substation"));
  const inside = await api.request<Inside>("cimoxide/substation", { uri: nl.toString(), id: amsterdam.id });
  const level = inside.groups[0].id;
  const add = async () => {
    const added = await api.request<{ edit: Parameters<typeof applyChanges>[0]; id: string }>("cimoxide/add", { uri: nl.toString(), parent: level, class: "Breaker" });
    assert.ok(Object.keys(added.edit.changes).some((u) => u.includes("_NL_EQ_")), "into NL's EQ file");
    assert.ok(await api.apply(added.edit), "the edit made");
    return added.id;
  };
  // Two in a row, as one adds in the tree.
  const first = await add();
  const second = await add();
  const written = fs.readFileSync(nl.fsPath, "utf8");
  const ssh = fs.readFileSync(file("_NL_SSH_").fsPath, "utf8");
  assert.ok(ssh.includes(first) && ssh.includes(second), "the SSH file, which VS Code changed, saved too");
  const counts = [first, second].map((id) => written.split(`rdf:ID="${id}"`).length - 1);
  const at = written.indexOf(`rdf:ID="${first}"`);
  assert.deepStrictEqual(counts, [1, 1], `written ${counts} times; first ${first}, second ${second}; around the first: ${JSON.stringify(written.slice(Math.max(0, at - 300), at + 900))}`);
  // And the server, reading it again, finds both in the substation.
  await until("both breakers, read again", async () => {
    // `null` while the set is revalidated.
    const now = await api.request<Inside | null>("cimoxide/substation", { uri: nl.toString(), id: amsterdam.id });
    const ids = new Set(now?.items.map((it) => it.id));
    return ids.has(first) && ids.has(second) ? true : undefined;
  }, 30000);
  await commands.executeCommand("workbench.action.closeAllEditors");
});

test("files chosen form a set of their own, from which their folder's set gives them up", async () => {
  type Hit = { label: string };
  const finds = async (uri: Uri, name: string) =>
    (await api.request<Hit[]>("cimoxide/search", { uri: uri.toString(), query: name })).some((h) => h.label === name);
  const be = ["_BE_EQ_", "_BE_SSH_", "_EQ_BD_"].map(file);
  const nl = file("_NL_EQ_");
  // The tree follows the active file: with the tests before's editors open, a late change of
  // tab (a slower machine) would show their folder's set instead of the set chosen.
  await commands.executeCommand("workbench.action.closeAllEditors");
  await api.chosen.set(be);
  // The BE files and the boundary alone: Brussels, not Amsterdam.
  await until("the set chosen, validated", async () => ((await finds(be[0], "PP_Brussels")) && !(await finds(be[0], "PP_Amsterdam")) ? true : undefined));
  // The rest of the folder: Amsterdam, not Brussels.
  await commands.executeCommand("cimoxide.revalidate", nl.toString());
  await until("the folder's set without them", async () => ((await finds(nl, "PP_Amsterdam")) && !(await finds(nl, "PP_Brussels")) ? true : undefined));
  // The tree shows the set chosen; chat reads the same files.
  assert.strictEqual(api.chosen.keyOf(api.modelTree.uri!), "chosen");
  const listed = JSON.parse(fs.readFileSync(api.chosen.setFile, "utf8")).files as string[];
  assert.deepStrictEqual([...listed].sort(), be.map((u) => u.fsPath).sort());
  // Folders again: the whole folder, one set.
  await api.chosen.set([]);
  await until("the folder's set again", async () => ((await finds(be[0], "PP_Amsterdam")) ? true : undefined));
  assert.deepStrictEqual(JSON.parse(fs.readFileSync(api.chosen.setFile, "utf8")).files, []);
});

test("a diagram that draws substations out is served as drawn", async () => {
  type Pages = { layouts: { id: string; name: string }[]; pages: Record<string, number> };
  // Once the folder's set, from which the test before took files, has them all again.
  const id = await until("the diagram drawing three substations out", async () => {
    const grid = await api.request<Pages>("cimoxide/grid", { uri: eq.toString() });
    // By name: the test inside a substation saved another.
    const found = grid.layouts.find((l) => l.name === "Diagram: Assembled")?.id as string;
    return grid.pages[found] === 3 ? found : undefined;
  });
  const page = await api.request<{ name: string; items: { class: string; location?: { uri: string } }[] }>("cimoxide/page", { uri: eq.toString(), id });
  assert.strictEqual(page.name, "Diagram: Assembled");
  const line = page.items.find((it) => it.class === "ACLineSegment");
  assert.ok(line?.location?.uri.includes("_EQ_"), "a line says where it is written");
  assert.strictEqual(await api.request("cimoxide/page", { uri: eq.toString(), id: "dl:none" }), null);
  // The one no diagram draws: every substation in a frame.
  const auto = await api.request<{ items: { class: string }[] }>("cimoxide/page", { uri: eq.toString(), id: "auto" });
  assert.strictEqual(auto.items.filter((it) => it.class === "Substation").length, 3);
  assert.strictEqual(await api.request("cimoxide/page", { uri: eq.toString(), id: "auto:dl:none" }), null);
  // A diagram laid out anew, a box for each of its substations.
  const layouts = (await api.request<{ layouts: { id: string; nodes: object }[] }>("cimoxide/grid", { uri: eq.toString() })).layouts;
  const schematic = await api.request<{ nodes: object }>("cimoxide/schematic", { uri: eq.toString(), id: layouts[0].id });
  assert.deepStrictEqual(Object.keys(schematic.nodes).sort(), Object.keys(layouts[0].nodes).sort());
});

/** `f` run with VS Code's messages answered by `answer`, and what they said. */
async function answering(answer: (message: string, items: unknown[]) => string | undefined, f: () => Thenable<unknown>): Promise<string[]> {
  const said: string[] = [];
  const own = window as unknown as Record<string, unknown>;
  const names = ["showInformationMessage", "showWarningMessage", "showErrorMessage"];
  const before = names.map((n) => own[n]);
  for (const n of names) {
    own[n] = async (message: string, ...items: unknown[]) => (said.push(message), answer(message, items));
  }
  try {
    await f();
  } finally {
    names.forEach((n, i) => (own[n] = before[i]));
  }
  return said;
}

const gridTabs = () => window.tabGroups.all.flatMap((g) => g.tabs).filter((t) => t.input instanceof TabInputWebview).length;

test("a MATPOWER case is converted into a folder beside it, which asks before it replaces", async () => {
  const dir = path.join(data, "cases");
  fs.mkdirSync(dir);
  const from = path.join(dir, "two.m");
  fs.writeFileSync(from, `function mpc = two
mpc.version = '2';
mpc.baseMVA = 100;
mpc.bus = [1 3 0 0 0 0 1 1 0 110 1 1.1 0.9; 2 1 10 5 0 0 1 1 0 110 1 1.1 0.9];
mpc.gen = [1 10 5 50 -50 1 100 1 50 0];
mpc.branch = [1 2 0.01 0.1 0 100 0 0 0 0 1 -360 360];
`);
  const uri = Uri.file(from);
  const tabs = gridTabs();
  let said = await answering(() => undefined, () => commands.executeCommand("cimoxide.convert", uri, [uri]));
  assert.match(said.join(), /^Converted two\.m from MATPOWER: 4 files in cases.two, \d+ notes?\.$/);
  const eqFile = path.join(dir, "two", "two_EQ.xml");
  assert.ok(fs.existsSync(eqFile));
  // The grid is offered, not opened.
  await new Promise((r) => setTimeout(r, 1000));
  assert.strictEqual(gridTabs(), tabs, "a grid opened");

  fs.writeFileSync(eqFile, "mine");
  said = await answering(() => undefined, () => commands.executeCommand("cimoxide.convert", uri));
  assert.match(said.join(), /^4 files of the conversion of two\.m already exist/);
  assert.strictEqual(fs.readFileSync(eqFile, "utf8"), "mine");
  said = await answering((_, items) => (items.includes("Replace") ? "Replace" : undefined), () => commands.executeCommand("cimoxide.convert", uri));
  assert.strictEqual(said.length, 2, said.join(" | "));
  assert.notStrictEqual(fs.readFileSync(eqFile, "utf8"), "mine");

  fs.writeFileSync(from, "disp('hello')");
  said = await answering(() => undefined, () => commands.executeCommand("cimoxide.convert", uri));
  assert.match(said.join(), /two\.m not converted/);
});

test("a pandapower network is converted, and a JSON file that is none is told of", async () => {
  const dir = path.join(data, "networks");
  fs.mkdirSync(dir);
  const from = path.join(dir, "net.json");
  fs.copyFileSync(path.join(__dirname, "../../../../crates/cimimport/tests/data/elements.json"), from);
  const said = await answering(() => undefined, () => commands.executeCommand("cimoxide.convert", Uri.file(from)));
  assert.match(said.join(), /^Converted net\.json from pandapower: \d files in networks.net, \d+ notes?\.$/);
  assert.ok(fs.existsSync(path.join(dir, "net", "net_EQ.xml")));

  const other = path.join(dir, "package.json");
  fs.writeFileSync(other, "{}");
  const no = await answering(() => undefined, () => commands.executeCommand("cimoxide.convert", Uri.file(other)));
  assert.match(no.join(), /package\.json not converted/);
});

test("the warning of a CGMES 2.4.15 file offers to convert its set", async () => {
  const dir = path.join(data, "old");
  fs.mkdirSync(dir);
  const old = Uri.file(path.join(dir, "a_EQ.xml"));
  fs.writeFileSync(old.fsPath, `<?xml version="1.0" encoding="UTF-8"?>
<rdf:RDF xmlns:cim="http://iec.ch/TC57/2013/CIM-schema-cim16#" xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<md:FullModel rdf:about="urn:uuid:eq"><md:Model.profile>http://entsoe.eu/CIM/EquipmentCore/3/1</md:Model.profile></md:FullModel>
<cim:BaseVoltage rdf:ID="_bv"><cim:BaseVoltage.nominalVoltage>10</cim:BaseVoltage.nominalVoltage></cim:BaseVoltage>
</rdf:RDF>
`);
  await window.showTextDocument(old);
  const warning = await until("the warning", () => languages.getDiagnostics(old).find((d) => d.code === "cgmes-2.4.15"));
  const actions = await commands.executeCommand<CodeAction[]>("vscode.executeCodeActionProvider", old, warning.range);
  const convert = actions.find((a) => a.title === "Convert to CGMES 3.0")?.command;
  assert.ok(convert, actions.map((a) => a.title).join(", "));
  const said = await answering(() => undefined, () => commands.executeCommand(convert.command, ...(convert.arguments ?? [])));
  assert.match(said.join(), /^Converted a_EQ\.xml from CGMES 2\.4\.15: 1 file in old-cgmes3/);
  const converted = path.join(data, "old-cgmes3", "a_EQ.xml");
  assert.ok(fs.readFileSync(converted, "utf8").includes("CoreEquipment-EU/3.0"));

  // Selected in the Explorer, its files are one conversion; one that is 3.0 already is told of.
  const other = Uri.file(path.join(dir, "b_EQ.xml"));
  fs.copyFileSync(old.fsPath, other.fsPath);
  fs.rmSync(path.join(data, "old-cgmes3"), { recursive: true });
  const both = await answering(() => undefined, () => commands.executeCommand("cimoxide.convert", old, [old, other]));
  assert.match(both.join(" | "), /^Converted a_EQ\.xml from CGMES 2\.4\.15: 2 files in old-cgmes3[^|]*$/);
  const again = await answering(() => undefined, () => commands.executeCommand("cimoxide.convert", Uri.file(converted)));
  assert.match(again.join(), /a_EQ\.xml not converted: .*2\.4\.15/);
  await commands.executeCommand("workbench.action.closeActiveEditor");
});

// Last: it removes a voltage level and what it holds, which the tests before look at.
test("the tree's delete, confirmed, is made and saved in every file, none left open unsaved", async () => {
  // The folder's set again, after the test before: revalidated first. The tree shows the set of
  // the file open, which the test before closed.
  await window.showTextDocument(eq);
  const vl = await until("the 110 kV level in PP_Brussels", async () =>
    (await api.request<Hit[]>("cimoxide/search", { uri: eq.toString(), query: "110.0" }))
      .find((h) => h.class === "VoltageLevel" && h.place === "PP_Brussels"));
  const holding = () => fs.readdirSync(data).filter((f) => f.endsWith(".xml") && fs.readFileSync(path.join(data, f), "utf8").includes(vl.id));
  const held = holding();
  assert.ok(held.length >= 2, held.join(", "));
  const asked: string[] = [];
  const confirm = window.showWarningMessage;
  (window as { showWarningMessage: unknown }).showWarningMessage = async (message: string) => (asked.push(message), "Delete");
  try {
    await commands.executeCommand("cimoxide.model.deleteAll", { id: vl.id, class: vl.class, label: vl.label, key: vl.id });
  } finally {
    (window as { showWarningMessage: unknown }).showWarningMessage = confirm;
  }
  assert.strictEqual(asked.length, 1, "asked once before deleting");
  assert.deepStrictEqual(holding(), [], "files on disk still write the level or refer to it");
  const dirty = workspace.textDocuments.filter((d) => d.isDirty).map((d) => d.uri.path.split("/").pop() as string);
  assert.deepStrictEqual(dirty.filter((f) => held.includes(f)), [], "left unsaved");
});

export async function run(): Promise<void> {
  let failed = 0;
  for (const [name, f] of tests) {
    try {
      await f();
      console.log(`  ✓ ${name}`);
    } catch (e) {
      failed++;
      console.error(`  ✗ ${name}\n    ${e instanceof Error ? e.stack ?? e.message : e}`);
    }
  }
  if (failed) throw new Error(`${failed} of ${tests.length} test(s) failed`);
}
