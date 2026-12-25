// Applying the server's workspace edits, and writing them to disk: an edit left unsaved in a file no
// editor shows goes unseen, and one saved in only some of its files leaves references to what is gone.
// VS Code passes no document over 50 MB to extensions, and an edit it is asked to make to one is not
// reliably written: such a file is changed on disk here. The server reads both from there.

import * as fs from "fs";
import { CodeAction, Command, commands, ExtensionContext, Uri, window, workspace, WorkspaceEdit } from "vscode";
import { LanguageClient, Middleware, TextEdit as LspTextEdit, WorkspaceEdit as LspWorkspaceEdit } from "vscode-languageclient/node";

/** VS Code's limit for passing a document to extensions. */
export const SYNC_LIMIT = 50 * 1024 * 1024;

/** Whether `uri` names a file on disk over [`SYNC_LIMIT`]. */
export function overLimit(uri: string): boolean {
  try {
    return fs.statSync(Uri.parse(uri).fsPath).size > SYNC_LIMIT;
  } catch {
    return false;
  }
}

/** `text` with `edits` made: positions in lines and UTF-16 code units, as LSP's. */
export function edited(text: string, edits: LspTextEdit[]): string {
  const starts = [0];
  for (let i = text.indexOf("\n"); i >= 0; i = text.indexOf("\n", i + 1)) starts.push(i + 1);
  const offset = (p: { line: number; character: number }) =>
    Math.min(text.length, (p.line < starts.length ? starts[p.line] : text.length) + p.character);
  const spans = edits
    .map((e) => ({ from: offset(e.range.start), to: offset(e.range.end), text: e.newText }))
    .sort((a, b) => a.from - b.from || a.to - b.to);
  const parts: string[] = [];
  let at = 0;
  for (const s of spans) {
    parts.push(text.slice(at, s.from), s.text);
    at = Math.max(at, s.to);
  }
  parts.push(text.slice(at));
  return parts.join("");
}

const nameOf = (uri: Uri) => uri.path.split("/").pop() ?? uri.toString();

/** Saves those of `uris` that have changes; says so if one is not saved. */
async function save(uris: Uri[]): Promise<void> {
  const unsaved: string[] = [];
  for (const uri of uris) {
    const doc = await workspace.openTextDocument(uri);
    if (doc.isDirty && !(await doc.save())) unsaved.push(nameOf(uri));
  }
  if (unsaved.length) {
    window.showErrorMessage(`cimoxide: the change is not saved in ${unsaved.join(", ")}; save them, or the model set is left changed in part.`);
  }
}

/** The command a quick fix ends with: the files it changed, then what else it does. */
const FIXED = "cimoxide.fixed";

/** What VS Code itself applies, the editor's quick fixes and *Rename Symbol*, saved as well. */
export function registerSaving(context: ExtensionContext): void {
  context.subscriptions.push(
    commands.registerCommand(FIXED, async (uris: string[], then?: Command) => {
      await save(uris.map((u) => Uri.parse(u)));
      if (then) await commands.executeCommand(then.command, ...(then.arguments ?? []));
    }),
    // A rename says nothing when it is made, if it is (it may be previewed first, or cancelled): so
    // its files are saved as each changes to what it was to write. VS Code would save them only if
    // there are several, and by a setting.
    workspace.onDidChangeTextDocument(({ document, contentChanges }) => {
      const texts = renaming.get(document.uri.toString());
      if (!texts || !contentChanges.length || !contentChanges.every((c) => texts.has(c.text))) return;
      renaming.delete(document.uri.toString());
      void save([document.uri]);
    }),
  );
}

/** The files the last rename is to change, and what it writes in each. */
let renaming = new Map<string, Set<string>>();

const filesOf = (edit: WorkspaceEdit) => edit.entries().map(([uri]) => uri.toString());

export const saving: Middleware = {
  async provideCodeActions(document, range, context, token, next) {
    const found = await next(document, range, context, token);
    for (const a of found ?? []) {
      if (a instanceof CodeAction && a.edit) a.command = { title: a.title, command: FIXED, arguments: [filesOf(a.edit), a.command] };
    }
    return found;
  },
  async provideRenameEdits(document, position, newName, token, next) {
    const edit = await next(document, position, newName, token);
    renaming = new Map(edit?.entries().map(([uri, edits]) => [uri.toString(), new Set(edits.map((e) => e.newText))]));
    return edit;
  },
};

/**
 * Makes the server's `edit` and saves it: on disk for each file over 50 MB, through VS Code for the
 * rest. The files it changed, or `undefined` if VS Code did not make its part.
 */
export async function applyEdit(client: LanguageClient, edit: LspWorkspaceEdit): Promise<Uri[] | undefined> {
  const onDisk = new Map<string, LspTextEdit[]>();
  const take = (uri: string, edits: LspTextEdit[]) => onDisk.set(uri, [...(onDisk.get(uri) ?? []), ...edits]);
  const rest: LspWorkspaceEdit = {};
  if (edit.changes) {
    for (const [uri, edits] of Object.entries(edit.changes)) {
      if (overLimit(uri)) take(uri, edits);
      else (rest.changes ??= {})[uri] = edits;
    }
  }
  if (edit.documentChanges) {
    for (const change of edit.documentChanges) {
      if ("textDocument" in change && overLimit(change.textDocument.uri)) take(change.textDocument.uri, change.edits as LspTextEdit[]);
      else (rest.documentChanges ??= []).push(change);
    }
  }
  const changed: Uri[] = [];
  for (const [uri, edits] of onDisk) {
    const path = Uri.parse(uri).fsPath;
    fs.writeFileSync(path, edited(fs.readFileSync(path, "utf8"), edits));
    changed.push(Uri.parse(uri));
  }
  if (rest.changes || rest.documentChanges) {
    const converted = await client.protocol2CodeConverter.asWorkspaceEdit(rest);
    if (!converted || !(await workspace.applyEdit(converted))) return onDisk.size ? changed : undefined;
    const files = converted.entries().map(([u]) => u);
    await save(files);
    changed.push(...files);
  }
  if (changed.length) window.setStatusBarMessage(`cimoxide: written to ${changed.map(nameOf).join(", ")}`, 8000);
  return changed;
}
