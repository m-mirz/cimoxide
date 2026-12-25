// Converts grids of other formats, and CGMES 2.4.15 model sets, to CGMES 3.0:
// a file from the Explorer or the command palette, a set from the quick fix on
// the warning that its files are 2.4.15. The language server converts
// (`cimoxide/convert`) into a folder of its own; the notes on what it assumed
// or left out go to an output channel.

import * as path from "path";
import { commands, ExtensionContext, languages, OutputChannel, ProgressLocation, Uri, window, workspace } from "vscode";
import { LanguageClient } from "vscode-languageclient/node";
import { activeTabFile } from "./open";

/** The formats, by extension, as `cimimport::Format` has them; package.json's menu lists them too. */
const FORMATS = ["m", "uct", "raw", "rawx", "dgs"];
/** The code of the server's warning that a file is CGMES 2.4.15. */
const OLD = "cgmes-2.4.15";

/** The `cimoxide/convert` response. */
interface Done {
  from: string;
  files: string[];
  notes: string[];
  /** Files already there: nothing is written until told to overwrite. */
  exist: string[];
  /** Other CIM files in the folder, now of the same set. */
  others: number;
}

const convertible = (uri: Uri) => FORMATS.includes(path.extname(uri.fsPath).slice(1).toLowerCase());
const plural = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"}`;

/** Where `uri` is converted to: a folder beside it, named after it, or after the folder of its set. */
function target(uri: Uri): Uri {
  const folder = path.dirname(uri.fsPath);
  if (convertible(uri)) return Uri.file(path.join(folder, path.parse(uri.fsPath).name));
  // Beside the workspace it would not be seen.
  const root = workspace.workspaceFolders?.some((f) => f.uri.fsPath === folder);
  return Uri.file(root ? path.join(folder, "cgmes3") : `${folder}-cgmes3`);
}

/** The file to convert when none is given: the active one if it can be, else those picked. */
async function pick(): Promise<Uri[]> {
  const active = activeTabFile();
  const old = active && languages.getDiagnostics(active).some((d) => d.code === OLD);
  if (active && (old || convertible(active))) return [active];
  const picked = await window.showOpenDialog({
    canSelectMany: true,
    defaultUri: active ? Uri.file(path.dirname(active.fsPath)) : workspace.workspaceFolders?.[0]?.uri,
    filters: { "MATPOWER, UCTE-DEF, PSS/E, PowerFactory DGS": FORMATS },
    openLabel: "Convert",
    title: "Convert to CGMES",
  });
  return picked ?? [];
}

/** Converts `uri`, asking before it replaces files; `undefined` if told not to. */
async function convert(client: LanguageClient, uri: Uri, out: Uri): Promise<Done | undefined> {
  const run = (overwrite: boolean) =>
    window.withProgress(
      { location: ProgressLocation.Notification, title: `Converting ${path.basename(uri.fsPath)} to CGMES…` },
      () => client.sendRequest<Done>("cimoxide/convert", { uri: uri.toString(), out: out.toString(), overwrite }),
    );
  const done = await run(false);
  if (!done.exist.length) return done;
  const answer = await window.showWarningMessage(
    `${plural(done.exist.length, "file")} of the conversion of ${path.basename(uri.fsPath)} already ${done.exist.length === 1 ? "exists" : "exist"} in ${workspace.asRelativePath(out)}.`,
    { modal: true, detail: done.exist.join("\n") },
    "Replace",
  );
  return answer === "Replace" ? run(true) : undefined;
}

async function convertAll(client: LanguageClient | undefined, notes: OutputChannel, uris: Uri[]): Promise<void> {
  if (!client) {
    window.showErrorMessage("cimoxide: the language server, which converts, is not running.");
    return;
  }
  const all: { uri: Uri; out: Uri; done: Done }[] = [];
  for (const uri of uris) {
    const out = target(uri);
    try {
      const done = await convert(client, uri, out);
      if (!done) continue;
      all.push({ uri, out, done });
      notes.appendLine(`${uri.fsPath}, from ${done.from}, to ${out.fsPath}:`);
      for (const f of done.files) notes.appendLine(`  ${path.basename(Uri.parse(f).fsPath)}`);
      for (const n of done.notes) notes.appendLine(`  note: ${n}`);
      notes.appendLine("");
    } catch (e) {
      // Not awaited: the message stays until dismissed.
      window.showErrorMessage(`cimoxide: ${path.basename(uri.fsPath)} not converted: ${e instanceof Error ? e.message : e}`);
    }
  }
  if (!all.length) return;
  const files = all.reduce((n, c) => n + c.done.files.length, 0);
  const said = all.reduce((n, c) => n + c.done.notes.length, 0);
  const [{ uri, out, done }] = all;
  const what = all.length > 1 ? `${all.length} grids` : `${path.basename(uri.fsPath)} from ${done.from}`;
  const where = all.length > 1 ? "" : ` in ${workspace.asRelativePath(out)}`;
  const others = all.reduce((n, c) => n + c.done.others, 0);
  const mixed = others ? ` ${plural(others, "other CIM file")} there ${others === 1 ? "is" : "are"} now of the same model set.` : "";
  const actions = [...(said ? ["Show notes"] : []), ...(all.length === 1 ? ["Show grid"] : [])];
  const show = others ? window.showWarningMessage : window.showInformationMessage;
  void show(`Converted ${what}: ${plural(files, "file")}${where}, ${plural(said, "note")}.${mixed}`, ...actions).then((answer) => {
    if (answer === "Show notes") notes.show();
    if (answer === "Show grid") void commands.executeCommand("cimoxide.showGrid", Uri.parse(done.files[0]));
  });
}

export function registerConvert(context: ExtensionContext, client: () => LanguageClient | undefined): void {
  const notes = window.createOutputChannel("cimoxide conversions");
  context.subscriptions.push(
    notes,
    // From the Explorer: the file clicked and those selected; from the quick fix, the file's URI as text.
    commands.registerCommand("cimoxide.convert", async (uri?: Uri | string, uris?: Uri[]) => {
      const one = typeof uri === "string" ? Uri.parse(uri) : uri;
      const selected = uris?.filter(convertible) ?? [];
      const files = selected.length ? selected : one ? [one] : await pick();
      if (files.length) await convertAll(client(), notes, files);
    }),
  );
}
