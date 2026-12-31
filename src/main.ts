// Riddle RAR UI entry point: wires the toolbar, browser, dialogs and jobs together.
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import {
  api,
  errorText,
  FORMAT_EXT,
  ARCHIVE_EXTS,
  isCmdError,
  looksLikeArchive,
  type AppInfo,
  type BatchReport,
  type Benchmark,
  type Checksums,
  type Entry,
  type Health,
  type JobEvent,
  type ScanReport,
  type Settings,
  type ShellRequest,
} from "./api";
import { ArchiveModel, FileList, FolderTree, parentOf } from "./browser";
import { aboutDialog, askPassword, choose, confirm, createDialog, DONATE_URL, extractDialog, PORTFOLIO_URL, RELEASES_URL, settingsDialog } from "./dialogs";
import { fileIcon, ui } from "./icons";
import { JobPanel } from "./jobs";
import { updateApp, type UpdateHooks } from "./updater";
import { archiveInfoDialog, batchExtractDialog, batchReportDialog, benchmarkDialog, checksumDialog, convertDialog, healthDialog, protectDialog, renameDialog, scanDialog } from "./tools";
import { applyTheme, loadCustomThemes } from "./themes";
import { $, baseName, debounce, dirName, formatSize, h, plural } from "./util";
import appIcon from "./assets/app-icon.png";

// ------------------------------------------------------------ state

let settings: Settings;
let info: AppInfo | null = null;
let model: ArchiveModel | null = null;
let cwd = "";
let query = "";
/** Passwords typed this session, per archive path. Never written to disk. */
const passwords = new Map<string, string>();
/** Archives whose saved passwords were already tried, so a failed lookup isn't repeated. */
const savedTried = new Set<string>();
/** Passwords typed with "Remember" ticked; saved once they turn out to work. */
const rememberWhenOk = new Map<string, string>();
/** Extract jobs whose folder should open when they finish. */
const openWhenDone = new Set<number>();
/** Jobs to retry with a password if they fail for lack of one. */
const retryWithPassword = new Map<number, { archive: string; run: (pw: string) => Promise<number> }>();
/** The file a scan or damage check job is about. */
const jobPaths = new Map<number, string>();
let draggingOut = false;
/** Checksum jobs started for a file inside the archive: job id to the name to show. */
const checksumLabels = new Map<number, string>();

// ------------------------------------------------------------ elements

const listEl = $("#list");
const list = new FileList(listEl, {
  open: (e) => void openEntry(e),
  context: (ev, items) => showContextMenu(ev, items),
  selectionChanged: () => {
    updateStatus();
    schedulePreview();
  },
  dragOut: (items) => void dragOut(items),
});
const tree = new FolderTree($("#tree"), (dir) => navigate(dir));
const jobPanel = new JobPanel($("#jobs"), (ev) => void jobFinished(ev), (p) => void openArchive(p));
const searchInput = $("#search") as HTMLInputElement;

function toolbarButton(id: string, icon: string, label: string, onClick: () => void): void {
  const b = $(id);
  b.innerHTML = icon;
  b.append(h("span", {}, label));
  b.addEventListener("click", onClick);
}

function iconButton(id: string, icon: string, onClick: () => void): void {
  const b = $(id);
  b.innerHTML = icon;
  b.addEventListener("click", onClick);
}

toolbarButton("#btn-open", ui.open, "Open", () => void pickAndOpen());
toolbarButton("#btn-extract", ui.extract, "Extract", () => void extractFlow());
toolbarButton("#btn-new", ui.create, "New", () => void createFlow([]));
toolbarButton("#btn-add", ui.add, "Add", () => void addFlow());
toolbarButton("#btn-test", ui.test, "Test", () => void testFlow());
toolbarButton("#btn-delete", ui.trash, "Delete", () => void deleteFlow(list.selected()));
toolbarButton("#btn-tools", ui.tools, "Tools", () => showToolsMenu($("#btn-tools")));
iconButton("#btn-settings", ui.settings, () => void openSettings());
iconButton("#btn-about", ui.info, () => aboutDialog(info, () => void updateApp(updateHooks, true)));
iconButton("#btn-up", ui.up, () => goUp());
$("#search-icon").innerHTML = ui.search;
$("#drop-icon").innerHTML = ui.extract;
($("#brand-icon") as HTMLImageElement).src = appIcon;
($("#start-icon") as HTMLImageElement).src = appIcon;
$("#start-open").innerHTML = ui.open;
$("#start-open").append("Open archive…");
$("#start-open").addEventListener("click", () => void pickAndOpen());
$("#start-new").innerHTML = ui.create;
$("#start-new").append("Create archive…");
$("#start-new").addEventListener("click", () => void createFlow([]));
$("#status-link").addEventListener("click", () => void openUrl(PORTFOLIO_URL));
$("#status-donate").insertAdjacentHTML("afterbegin", ui.heart);
$("#status-donate").addEventListener("click", () => void openUrl(DONATE_URL));

// ------------------------------------------------------------ toasts

function toast(message: string, kind: "ok" | "error" | "info" = "info", ms = 5000, action?: { label: string; run: () => void }): void {
  const close = h("button", { class: "iconbtn", "aria-label": "Dismiss" });
  close.innerHTML = ui.close;
  const msg = h("div", { class: "msg" }, message);
  if (action) {
    const b = h("button", { class: "btn small primary", type: "button", style: "margin-top:8px" }, action.label);
    b.addEventListener("click", () => {
      t.remove();
      action.run();
    });
    msg.append(h("div", {}, b));
  }
  const t = h("div", { class: `toast ${kind}`, role: kind === "error" ? "alert" : "status" }, msg, close);
  close.addEventListener("click", () => t.remove());
  $("#toasts").append(t);
  if (ms > 0) window.setTimeout(() => t.remove(), kind === "error" ? ms * 2 : ms);
}

/** Opens a file or folder with the system's default app, reporting failures. */
function openInSystem(path: string): void {
  openPath(path).catch((e) => toast(`Couldn't open ${baseName(path)}: ${errorText(e)}`, "error"));
}

// Surface unexpected errors instead of failing silently.
window.addEventListener("error", (e) => toast(`Something went wrong: ${e.message}`, "error"));
window.addEventListener("unhandledrejection", (e) => {
  if (isCmdError(e.reason) && e.reason.kind === "cancelled") return;
  toast(`Something went wrong: ${errorText(e.reason)}`, "error");
});

// ------------------------------------------------------------ opening and browsing

async function pickAndOpen(): Promise<void> {
  const p = await openDialog({
    title: "Open archive",
    multiple: false,
    filters: [
      { name: "Archives", extensions: ["7z", "zip", "rar", "tar", "gz", "tgz", "xz", "txz", "bz2", "zst", "tzst", "iso", "cab", "wim", "arj", "lzh", "001", "jar"] },
      { name: "All files", extensions: ["*"] },
    ],
  });
  if (typeof p === "string") await openArchive(p);
}

const warnedProblems = new Set<string>();

async function openArchive(path: string, keepDir = false): Promise<void> {
  let password = passwords.get(path) ?? null;
  let wrong = false;
  for (;;) {
    try {
      setStatus(`Opening ${baseName(path)}…`);
      const listing = await api.openArchive(path, password);
      passwordWorked(path, password);
      // Say it once per archive, not on every reload.
      if (listing.problems.length && !warnedProblems.has(path)) {
        warnedProblems.add(path);
        toast(`${baseName(path)}: ${listing.problems.join(" ")}`, "error", 15000);
      }
      const prevDir = cwd;
      model = new ArchiveModel(listing);
      list.setModel(model);
      tree.setModel(model);
      query = "";
      searchInput.value = "";
      $("#start").hidden = true;
      $("#browser").hidden = false;
      void getCurrentWindow().setTitle(`${model.name} - Riddle RAR`);
      navigate(keepDir && model.hasDir(prevDir) ? prevDir : "");
      renderChips();
      renderPreview();
      list.focus();
      settings = await api.getSettings();
      return;
    } catch (e) {
      if (isCmdError(e) && (e.kind === "passwordRequired" || e.kind === "wrongPassword")) {
        wrong = wrong || e.kind === "wrongPassword" || password !== null;
        const pw = await getPassword(path, wrong);
        if (pw === null) {
          setStatus("Ready");
          return;
        }
        password = pw;
        wrong = true;
        continue;
      }
      setStatus("Ready");
      toast(`Couldn't open ${baseName(path)}: ${errorText(e)}`, "error");
      return;
    }
  }
}

function closeArchive(): void {
  model = null;
  list.setModel(null);
  tree.setModel(null);
  $("#browser").hidden = true;
  $("#start").hidden = false;
  void getCurrentWindow().setTitle("Riddle RAR");
  renderRecent();
  updateToolbar();
  setStatus("Ready");
}

function navigate(dir: string): void {
  if (!model) return;
  cwd = model.hasDir(dir) ? dir : "";
  if (query) {
    query = "";
    searchInput.value = "";
  }
  list.show(model.childrenOf(cwd), false);
  tree.setActive(cwd);
  renderCrumbs();
  updateToolbar();
}

function goUp(): void {
  if (!model) return;
  if (query) return navigate(cwd);
  if (cwd) {
    const from = cwd;
    navigate(parentOf(cwd));
    list.selectPath(from);
  }
}

function renderCrumbs(): void {
  const crumbs = $("#crumbs");
  if (!model) return crumbs.replaceChildren();
  const parts: Node[] = [];
  const crumb = (label: string, dir: string) => {
    const b = h("button", { class: "crumb", title: dir || model!.listing.path }, label);
    b.addEventListener("click", () => navigate(dir));
    return b;
  };
  parts.push(crumb(model.name, ""));
  if (query) {
    const s = h("span", {});
    s.innerHTML = ui.chevron;
    parts.push(s, h("button", { class: "crumb" }, `Search: "${query}"`));
  } else {
    let acc = "";
    for (const seg of cwd ? cwd.split("/") : []) {
      acc = acc ? `${acc}/${seg}` : seg;
      const s = h("span", {});
      s.innerHTML = ui.chevron;
      parts.push(s, crumb(seg, acc));
    }
  }
  crumbs.replaceChildren(...parts);
  ($("#btn-up") as HTMLButtonElement).disabled = !cwd && !query;
}

function renderChips(): void {
  const chips = $("#chips");
  if (!model) return chips.replaceChildren();
  const l = model.listing;
  const out: Node[] = [h("span", { class: "chip accent" }, l.format.toUpperCase())];
  if (l.method) out.push(h("span", { class: "chip opt", title: "Compression method" }, l.method.split(" ")[0]));
  if (l.solid) out.push(h("span", { class: "chip", title: "Solid archive: files are compressed together" }, "Solid"));
  if (model.anyEncrypted || passwords.has(l.path)) {
    const c = h("span", { class: "chip", title: "Password protected" });
    c.innerHTML = ui.lock;
    c.append("Encrypted");
    out.push(c);
  }
  if (l.hasRecovery) {
    const c = h("span", { class: "chip", title: "A recovery file (.rrec) is next to this archive, so damage can be repaired" });
    c.innerHTML = ui.shield;
    c.append("Recovery data");
    out.push(c);
  }
  if (!l.canModify) out.push(h("span", { class: "chip", title: "This format can be opened and extracted, not changed" }, "Read-only"));
  if (l.problems.length) {
    const c = h("button", { class: "chip warn", type: "button", title: l.problems.join("\n") });
    c.innerHTML = ui.info;
    c.append("Incomplete or damaged");
    c.addEventListener("click", () => toast(l.problems.join(" "), "error", 15000));
    out.unshift(c);
  }
  chips.replaceChildren(...out);
}

function updateToolbar(): void {
  const open = model !== null;
  const canModify = open && model!.listing.canModify;
  ($("#btn-extract") as HTMLButtonElement).disabled = !open;
  ($("#btn-add") as HTMLButtonElement).disabled = !canModify;
  ($("#btn-test") as HTMLButtonElement).disabled = !open;
  ($("#btn-delete") as HTMLButtonElement).disabled = !canModify || list.selected().length === 0;
  searchInput.disabled = !open;
}

function setStatus(text: string): void {
  $("#status-text").textContent = text;
}

function updateStatus(): void {
  updateToolbar();
  if (!model) return;
  const sel = list.selected();
  if (sel.length) {
    const size = sel.reduce((n, e) => n + model!.sizeOf(e), 0);
    setStatus(`${plural(sel.length, "item")} selected · ${formatSize(size)}`);
    return;
  }
  const packed = model.listing.physicalSize;
  const ratio = model.totalSize ? ` · ${Math.round((packed / model.totalSize) * 100)}% of original` : "";
  setStatus(
    `${plural(model.dirCount, "folder")}, ${plural(model.fileCount, "file")} · ${formatSize(model.totalSize)} unpacked · ${formatSize(packed)} archive${ratio}`,
  );
}

const runSearch = debounce(() => {
  if (!model) return;
  query = searchInput.value.trim();
  if (!query) return navigate(cwd);
  const results = model.search(query);
  list.show(results, true);
  renderCrumbs();
}, 120);
searchInput.addEventListener("input", runSearch);
searchInput.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    searchInput.value = "";
    runSearch();
    list.focus();
  } else if (e.key === "ArrowDown" || e.key === "Enter") {
    e.preventDefault();
    list.focus();
  }
});

/** Double-click or Enter: open a folder, open a nested archive, or open a file with its app. */
/** Files opened from an archive, by their temp path, so saved edits can go back in. */
const editedFiles = new Map<string, { archive: string; entry: string }>();
/** Temp files whose "update the archive?" question is on screen. */
const askingAboutEdit = new Set<string>();

async function tempFileChanged(path: string): Promise<void> {
  const edit = editedFiles.get(path);
  if (!edit || askingAboutEdit.has(path)) return;
  askingAboutEdit.add(path);
  try {
    const name = baseName(edit.entry);
    const what = await choose(
      "Update the archive?",
      `${name} was changed after you opened it from ${baseName(edit.archive)}. Put the changed file back into the archive?`,
      [
        { value: "no", label: "Not now" },
        { value: "yes", label: "Update archive", primary: true },
      ],
    );
    if (what !== "yes") return;
    const { archive } = edit;
    const run = (pw: string | null) => api.startAdd(archive, [path], parentOf(edit.entry), pw);
    const id = await run(passwords.get(archive) ?? null);
    retryWithPassword.set(id, { archive, run });
    updatedEdits.set(id, name);
  } finally {
    askingAboutEdit.delete(path);
  }
}
/** Add jobs that put an edited file back, for a clearer message when done. */
const updatedEdits = new Map<number, string>();

async function openEntry(e: Entry): Promise<void> {
  if (!model) return;
  if (e.isDir) return navigate(e.path);
  try {
    setStatus(`Opening ${baseName(e.path)}…`);
    const archive = model.listing.path;
    const [path] = await withPassword(archive, (pw) => api.extractTemp(archive, [e.path], parentOf(e.path), pw));
    if (looksLikeArchive(path)) await openArchive(path);
    else {
      openInSystem(path);
      if (model.listing.canModify) {
        editedFiles.set(path, { archive, entry: e.path });
        void api.watchTempFile(path);
      }
    }
    updateStatus();
  } catch (err) {
    if (!(isCmdError(err) && err.kind === "cancelled")) toast(`Couldn't open ${baseName(e.path)}: ${errorText(err)}`, "error");
    updateStatus();
  }
}

/**
 * Finds the password for a locked archive: first a saved password that opens
 * it (tried once per archive per session), otherwise by asking.
 */
async function getPassword(archive: string, wrong: boolean): Promise<string | null> {
  if (settings.trySavedPasswords && !savedTried.has(archive)) {
    savedTried.add(archive);
    setStatus(`Trying saved passwords for ${baseName(archive)}…`);
    const found = await api.findSavedPassword(archive).catch(() => null);
    updateStatus();
    if (found) return found;
  }
  const answer = await askPassword(baseName(archive), wrong);
  if (!answer) return null;
  if (answer.remember) rememberWhenOk.set(archive, answer.password);
  else rememberWhenOk.delete(archive);
  return answer.password;
}

/** Keeps a working password for this session and saves it if the user asked. */
function passwordWorked(archive: string, pw: string | null): void {
  if (!pw) return;
  passwords.set(archive, pw);
  if (rememberWhenOk.get(archive) === pw) {
    rememberWhenOk.delete(archive);
    void api.rememberPassword(pw).then(
      () => toast("Password saved. Riddle RAR will try it on locked archives.", "ok"),
      (e) => toast(`Couldn't save the password: ${errorText(e)}`, "error"),
    );
  }
}

/** Runs `fn`, asking for the archive password if needed and retrying. */
async function withPassword<T>(archive: string, fn: (pw: string | null) => Promise<T>): Promise<T> {
  let pw = passwords.get(archive) ?? null;
  let wrong = false;
  for (;;) {
    try {
      const r = await fn(pw);
      passwordWorked(archive, pw);
      return r;
    } catch (e) {
      if (isCmdError(e) && (e.kind === "passwordRequired" || e.kind === "wrongPassword")) {
        const next = await getPassword(archive, wrong || e.kind === "wrongPassword");
        if (next === null) throw { kind: "cancelled", message: "Cancelled" };
        pw = next;
        wrong = true;
        continue;
      }
      throw e;
    }
  }
}

// ------------------------------------------------------------ flows

async function extractFlow(items?: Entry[]): Promise<void> {
  if (!model) return;
  const selected = items ?? list.selected();
  const choice = await extractDialog({
    archive: model.listing.path,
    singleRoot: model.singleRoot(),
    selectedCount: selected.length,
    settings,
  });
  if (!choice) return;
  const archive = model.listing.path;
  const paths = choice.onlySelected ? selected.map((e) => e.path) : [];
  const base = choice.onlySelected && !query ? cwd : "";
  if (choice.overwrite !== settings.overwrite || choice.openAfter !== settings.openFolderAfterExtract) {
    settings = await api.saveSettings({ ...settings, overwrite: choice.overwrite, openFolderAfterExtract: choice.openAfter });
  }
  const run = (pw: string | null) =>
    api.startExtract({ archive, dest: choice.dest, items: paths, base, password: pw, overwrite: choice.overwrite });
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
  if (choice.openAfter) openWhenDone.add(id);
}

/** Extract straight away with the smart folder, no dialog. */
async function quickExtract(items: Entry[]): Promise<void> {
  if (!model) return;
  const archive = model.listing.path;
  const dest = await api.extractTarget(archive, items.length ? true : model.singleRoot());
  const paths = items.map((e) => e.path);
  const run = (pw: string | null) =>
    api.startExtract({ archive, dest, items: paths, base: items.length && !query ? cwd : "", password: pw, overwrite: settings.overwrite });
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
  if (settings.openFolderAfterExtract) openWhenDone.add(id);
}

async function createFlow(sources: string[]): Promise<void> {
  const choice = await createDialog(sources, settings, async (profiles) => {
    settings = await api.saveSettings({ ...settings, profiles });
  });
  if (!choice) return;
  if (choice.format !== settings.createFormat) {
    settings = await api.saveSettings({ ...settings, createFormat: choice.format });
  }
  await api.startCreate(choice);
}

async function addFlow(paths?: string[]): Promise<void> {
  if (!model || !model.listing.canModify) return;
  let sources = paths;
  if (!sources) {
    const picked = await openDialog({ multiple: true, title: `Add files to ${model.name}` });
    sources = Array.isArray(picked) ? picked : picked ? [picked] : [];
  }
  if (!sources.length) return;
  const archive = model.listing.path;
  const inside = query ? "" : cwd;
  const run = (pw: string | null) => api.startAdd(archive, sources!, inside, pw);
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
}

async function deleteFlow(items: Entry[]): Promise<void> {
  if (!model || !model.listing.canModify || !items.length) return;
  if (settings.confirmDelete) {
    const what = items.length === 1 ? `"${baseName(items[0].path)}"` : plural(items.length, "item");
    const ok = await confirm("Delete from archive?", `Delete ${what} from ${model.name}? This can't be undone.`, "Delete", true);
    if (!ok) return;
  }
  const archive = model.listing.path;
  const paths = items.map((e) => e.path);
  const run = (pw: string | null) => api.startDelete(archive, paths, pw);
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
}

async function testFlow(): Promise<void> {
  if (!model) return;
  const archive = model.listing.path;
  const run = (pw: string | null) => api.startTest(archive, pw);
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
}

async function jobFinished(ev: JobEvent): Promise<void> {
  const retry = retryWithPassword.get(ev.id);
  retryWithPassword.delete(ev.id);
  const wantOpen = openWhenDone.delete(ev.id);
  if (ev.state === "failed" && retry && (ev.errorKind === "passwordRequired" || ev.errorKind === "wrongPassword")) {
    const { archive } = retry;
    const pw = await getPassword(archive, ev.errorKind === "wrongPassword");
    if (pw !== null) {
      // The failed attempt is not an error the user needs to see any more.
      jobPanel.dismiss(ev.id);
      passwords.set(archive, pw);
      const id = await retry.run(pw);
      retryWithPassword.set(id, retry);
      const edited = updatedEdits.get(ev.id);
      if (edited) updatedEdits.set(id, edited);
      if (wantOpen) openWhenDone.add(id);
    }
    return;
  }
  const checksumLabel = checksumLabels.get(ev.id);
  checksumLabels.delete(ev.id);
  const jobPath = jobPaths.get(ev.id) ?? "";
  jobPaths.delete(ev.id);
  if (ev.state === "done" && retry) passwordWorked(retry.archive, passwords.get(retry.archive) ?? null);
  if (ev.state === "done") {
    if (ev.kind === "batch-extract" && ev.result) batchReportDialog("extract", ev.result as BatchReport, openInSystem);
    if (ev.kind === "batch-test" && ev.result) batchReportDialog("test", ev.result as BatchReport, openInSystem);
    const edited = updatedEdits.get(ev.id);
    updatedEdits.delete(ev.id);
    if (edited) toast(`Updated ${edited} in the archive.`, "ok");
    if (ev.warning) toast(`${ev.title.replace(/^\w+ /, "")}: ${ev.warning}`, "error", 15000);
    else if (ev.kind === "test") toast(`${ev.title.replace(/^Testing /, "")} is OK. No errors found.`, "ok");
    if (ev.kind === "extract" && wantOpen && ev.output) openInSystem(ev.output);
    if (ev.kind === "create" && ev.output) toast(`Created ${baseName(ev.output)}`, "ok");
    if (ev.kind === "convert" && ev.output) toast(`Converted to ${baseName(ev.output)}`, "ok");
    if (ev.kind === "sfx" && ev.output) toast(`Made ${baseName(ev.output)}. It unpacks itself when run.`, "ok");
    if (ev.kind === "protect") toast("Recovery data added. Keep the .rrec file next to the archive.", "ok");
    if (ev.kind === "repair" && ev.output) toast(`Repaired. Saved as ${baseName(ev.output)}`, "ok", 9000);
    if (ev.kind === "scan" && ev.result) scanDialog(jobPath, ev.result as ScanReport);
    if (ev.kind === "checksum" && ev.result) checksumDialog(ev.result as Checksums, checksumLabel);
    if (ev.kind === "benchmark" && ev.result) benchmarkDialog(ev.result as Benchmark);
    if (ev.kind === "verify" && ev.result) {
      healthDialog(jobPath, ev.result as Health, () => void api.startRepair(jobPath), () => void testPath(jobPath));
    }
  } else if (ev.state === "failed") {
    toast(`${ev.title} failed: ${ev.error ?? "unknown error"}`, "error");
  }
  const refresh = ["add", "delete", "rename", "protect"].includes(ev.kind);
  if (refresh && model && ev.archive === model.listing.path) {
    await openArchive(model.listing.path, true);
  }
}

// ------------------------------------------------------------ drag and drop

async function dragOut(items: Entry[]): Promise<void> {
  if (!model || draggingOut) return;
  draggingOut = true;
  try {
    const archive = model.listing.path;
    const base = query ? "" : cwd;
    setStatus(`Preparing ${plural(items.length, "item")} to drag…`);
    const paths = await withPassword(archive, (pw) => api.extractTemp(archive, items.map((e) => e.path), base, pw));
    const icon = await api.dragIconPath();
    await startDrag({ item: paths, icon, mode: "copy" });
  } catch (e) {
    if (!(isCmdError(e) && e.kind === "cancelled")) toast(`Drag failed: ${errorText(e)}`, "error");
  } finally {
    // The OS may report the drop back to us; ignore it for a moment.
    window.setTimeout(() => (draggingOut = false), 400);
    updateStatus();
  }
}

function dropIntent(paths: string[]): { title: string; sub: string } {
  if (model?.listing.canModify) return { title: `Add to ${model.name}`, sub: cwd ? `Into folder ${cwd}` : "At the top level" };
  if (paths.length === 1 && looksLikeArchive(paths[0])) return { title: "Open archive", sub: baseName(paths[0]) };
  return { title: "Create a new archive", sub: plural(paths.length, "item") };
}

void getCurrentWebview().onDragDropEvent(async (event) => {
  const overlay = $("#drop-overlay");
  const p = event.payload;
  if (draggingOut) return;
  if (p.type === "enter") {
    const intent = dropIntent(p.paths);
    $("#drop-title").textContent = intent.title;
    $("#drop-sub").textContent = intent.sub;
    overlay.classList.add("show");
  } else if (p.type === "leave") {
    overlay.classList.remove("show");
  } else if (p.type === "drop") {
    overlay.classList.remove("show");
    await handleDrop(p.paths);
  }
});

async function handleDrop(paths: string[]): Promise<void> {
  if (!paths.length) return;
  const single = paths.length === 1 && looksLikeArchive(paths[0]);
  if (model?.listing.canModify) {
    if (single) {
      const what = await choose("Open or add?", `${baseName(paths[0])} is an archive. Open it, or add it into ${model.name}?`, [
        { value: "add", label: "Add to this archive" },
        { value: "open", label: "Open it", primary: true },
      ]);
      if (what === "open") return openArchive(paths[0]);
      if (what !== "add") return;
    }
    return addFlow(paths);
  }
  if (single) return openArchive(paths[0]);
  return createFlow(paths);
}

// ------------------------------------------------------------ menus

let openMenu: HTMLElement | null = null;

function closeMenu(): void {
  openMenu?.remove();
  openMenu = null;
}

type MenuItem = { label: string; icon?: string; kbd?: string; on?: boolean; disabled?: boolean; swatch?: string; run: () => void } | "sep";

function menu(x: number, y: number, items: MenuItem[]): void {
  closeMenu();
  const m = h("div", { class: "menu", role: "menu" });
  for (const it of items) {
    if (it === "sep") {
      m.append(h("hr"));
      continue;
    }
    const b = h("button", { role: "menuitem", class: it.on ? "on" : "", disabled: it.disabled });
    if (it.swatch) b.append(h("span", { class: "swatch", style: `background:${it.swatch}` }));
    else if (it.icon) b.insertAdjacentHTML("beforeend", it.icon);
    b.append(it.label);
    if (it.kbd) b.append(h("kbd", {}, it.kbd));
    b.addEventListener("click", () => {
      closeMenu();
      it.run();
    });
    m.append(b);
  }
  document.body.append(m);
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.min(x, window.innerWidth - r.width - 8)}px`;
  m.style.top = `${Math.min(y, window.innerHeight - r.height - 8)}px`;
  openMenu = m;
  (m.querySelector("button:not(:disabled)") as HTMLElement | null)?.focus();
}

window.addEventListener("mousedown", (e) => {
  if (openMenu && !openMenu.contains(e.target as Node)) closeMenu();
});
window.addEventListener("blur", closeMenu);

function showContextMenu(ev: MouseEvent, items: Entry[]): void {
  if (!model) return;
  const one = items.length === 1 ? items[0] : null;
  const canModify = model.listing.canModify;
  const entries: MenuItem[] = [];
  if (one) entries.push({ label: one.isDir ? "Open folder" : "Open", icon: one.isDir ? ui.open : ui.file, kbd: "Enter", run: () => void openEntry(one) });
  if (items.length) {
    entries.push(
      { label: "Extract here (smart)", icon: ui.extract, run: () => void quickExtract(items) },
      { label: "Extract to…", icon: ui.extract, kbd: "Ctrl E", run: () => void extractFlow(items) },
      "sep",
      { label: "Copy path inside archive", icon: ui.copy, run: () => void navigator.clipboard.writeText(items.map((e) => e.path).join("\n")) },
    );
    if (query && one) entries.push({ label: "Show in folder", icon: ui.open, run: () => (navigate(parentOf(one.path)), list.selectPath(one.path)) });
    if (one && !one.isDir) {
      entries.push(
        { label: "Preview", icon: ui.preview, kbd: "F3", on: settings.showPreview, run: () => void togglePreview(true) },
        { label: "Checksums (CRC32, SHA-256)", icon: ui.hash, run: () => void checksumEntry(one) },
      );
    }
    entries.push("sep");
    if (one) entries.push({ label: "Rename…", icon: ui.rename, kbd: "F2", disabled: !canModify, run: () => void renameFlow(one) });
    entries.push({ label: "Delete", icon: ui.trash, kbd: "Del", disabled: !canModify, run: () => void deleteFlow(items) });
  } else {
    entries.push(
      { label: "Extract all…", icon: ui.extract, run: () => void extractFlow([]) },
      { label: "Add files here…", icon: ui.add, disabled: !canModify, run: () => void addFlow() },
      { label: "Select all", icon: ui.check, kbd: "Ctrl A", run: () => list.selectAll() },
    );
  }
  menu(ev.clientX, ev.clientY, entries);
}

async function openSettings(): Promise<void> {
  await settingsDialog(settings, info, (s) => {
    void api.saveSettings(s).then((saved) => (settings = saved));
  });
}

// ------------------------------------------------------------ tools

let sfxOk = false;

/** The open archive, or one the user picks. */
async function targetArchive(title: string, extensions?: string[]): Promise<string | null> {
  if (model) return model.listing.path;
  const p = await openDialog({
    title,
    multiple: false,
    filters: [{ name: "Archives", extensions: extensions ?? ["7z", "zip", "rar", "tar", "gz", "tgz", "xz", "bz2", "zst", "iso", "cab", "wim", "001"] }, { name: "All files", extensions: ["*"] }],
  });
  return typeof p === "string" ? p : null;
}

async function pickAnyFile(title: string): Promise<string | null> {
  const p = await openDialog({ title, multiple: false });
  return typeof p === "string" ? p : null;
}

async function testPath(archive: string): Promise<void> {
  const run = (pw: string | null) => api.startTest(archive, pw);
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
}

async function pickArchives(title: string): Promise<string[]> {
  const picked = await openDialog({
    title,
    multiple: true,
    filters: [
      { name: "Archives", extensions: ARCHIVE_EXTS },
      { name: "All files", extensions: ["*"] },
    ],
  });
  return Array.isArray(picked) ? picked : picked ? [picked] : [];
}

async function batchExtractFlow(paths?: string[]): Promise<void> {
  const archives = paths ?? (await pickArchives("Extract many archives"));
  if (!archives.length) return;
  const choice = await batchExtractDialog(archives, settings, async () => {
    const f = await openDialog({ directory: true, multiple: false, title: "Extract all archives into" });
    return typeof f === "string" ? f : null;
  });
  if (!choice) return;
  await api.startBatchExtract(archives, choice.dest, choice.overwrite);
}

async function batchTestFlow(paths?: string[]): Promise<void> {
  const archives = paths ?? (await pickArchives("Test many archives"));
  if (archives.length) await api.startBatchTest(archives);
}

async function testAnyFlow(): Promise<void> {
  if (model) return testFlow();
  const p = await targetArchive("Test an archive");
  if (p) await testPath(p);
}

async function scanFlow(path?: string): Promise<void> {
  const target = path ?? (model ? model.listing.path : await pickAnyFile("Scan a file for viruses"));
  if (!target) return;
  const id = await api.startScan(target);
  jobPaths.set(id, target);
}

async function protectFlow(): Promise<void> {
  const archive = await targetArchive("Protect an archive with recovery data");
  if (!archive) return;
  const pct = await protectDialog(baseName(archive), settings.recoveryPercent);
  if (pct === null) return;
  if (pct !== settings.recoveryPercent) settings = await api.saveSettings({ ...settings, recoveryPercent: pct });
  await api.startProtect(archive, pct);
}

async function checkFlow(): Promise<void> {
  const archive = await targetArchive("Check an archive for damage");
  if (!archive) return;
  const id = await api.startCheckRecovery(archive);
  jobPaths.set(id, archive);
}

async function convertFlow(): Promise<void> {
  const archive = await targetArchive("Convert an archive");
  if (!archive) return;
  const choice = await convertDialog(baseName(archive), settings);
  if (!choice) return;
  const run = (pw: string | null) => api.startConvert(archive, choice.format, choice.level, pw, choice.newPassword);
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
}

async function sfxFlow(): Promise<void> {
  const archive = await targetArchive("Make a 7z archive self-extracting", ["7z"]);
  if (!archive) return;
  if (!archive.toLowerCase().endsWith(".7z")) {
    const ok = await confirm(
      "7z archives only",
      "Self-extracting files are made from 7z archives. Convert this archive to 7z first (Tools > Convert), then make it self-extracting.",
      "Convert now",
    );
    if (ok) await convertFlow();
    return;
  }
  await api.startMakeSfx(archive);
}

async function checksumFlow(): Promise<void> {
  const path = model ? model.listing.path : await pickAnyFile("Calculate checksums of a file");
  if (path) await api.startChecksum(path);
}

/** Checksums of a file inside the archive: extract it to temp, then hash it. */
async function checksumEntry(e: Entry): Promise<void> {
  if (!model) return;
  const archive = model.listing.path;
  try {
    const [path] = await withPassword(archive, (pw) => api.extractTemp(archive, [e.path], parentOf(e.path), pw));
    const id = await api.startChecksum(path);
    checksumLabels.set(id, e.path);
  } catch (err) {
    if (!(isCmdError(err) && err.kind === "cancelled")) toast(`Couldn't read ${baseName(e.path)}: ${errorText(err)}`, "error");
  }
}

async function renameFlow(e: Entry): Promise<void> {
  if (!model || !model.listing.canModify) return;
  const oldName = baseName(e.path);
  const name = await renameDialog(oldName, e.isDir);
  if (!name || !model) return;
  const parent = parentOf(e.path);
  if (model.childrenOf(parent).some((x) => baseName(x.path).toLowerCase() === name.toLowerCase() && x.path !== e.path)) {
    toast(`There is already an item called ${name} here.`, "error");
    return;
  }
  const archive = model.listing.path;
  const run = (pw: string | null) => api.startRename(archive, e.path, name, pw);
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
}

function showToolsMenu(anchor: HTMLElement): void {
  const r = anchor.getBoundingClientRect();
  const open = model !== null;
  const windows = info?.platform === "windows";
  const items: MenuItem[] = [
    { label: "Archive info", icon: ui.info, kbd: "Ctrl I", disabled: !open, run: () => model && archiveInfoDialog(model, model.anyEncrypted || passwords.has(model.listing.path)) },
    { label: "Find in archive", icon: ui.search, kbd: "Ctrl F", disabled: !open, run: () => (searchInput.focus(), searchInput.select()) },
    { label: "Preview pane", icon: ui.preview, kbd: "F3", on: settings.showPreview, run: () => void togglePreview() },
    "sep",
    { label: windows ? "Scan for viruses" : "Scan for viruses (Windows only)", icon: ui.shield, disabled: !windows, run: () => void scanFlow() },
    { label: "Test for errors", icon: ui.test, run: () => void testAnyFlow() },
    { label: "Extract many archives…", icon: ui.extract, run: () => void batchExtractFlow() },
    { label: "Test many archives…", icon: ui.test, run: () => void batchTestFlow() },
    { label: "Protect (add recovery data)…", icon: ui.shield, run: () => void protectFlow() },
    { label: "Check and repair…", icon: ui.repair, run: () => void checkFlow() },
    "sep",
    { label: "Convert to another format…", icon: ui.convert, run: () => void convertFlow() },
    { label: "Make self-extracting (.exe)", icon: ui.sfx, disabled: !sfxOk, run: () => void sfxFlow() },
    { label: open ? "Checksums of this archive" : "Checksums of a file…", icon: ui.hash, run: () => void checksumFlow() },
    "sep",
    { label: "Benchmark", icon: ui.gauge, run: () => void api.startBenchmark() },
  ];
  menu(r.left, r.bottom + 6, items);
}

// ------------------------------------------------------------ preview pane

const previewEl = $("#preview");
let previewToken = 0;
const PREVIEW_IMAGE = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif"];
/** Unknown files bigger than this aren't extracted just to find out they can't be shown. */
const PREVIEW_PROBE_MAX = 2 * 1024 * 1024;

const schedulePreview = debounce(() => renderPreview(), 160);

async function togglePreview(force?: boolean): Promise<void> {
  const show = force ?? !settings.showPreview;
  if (show !== settings.showPreview) settings = await api.saveSettings({ ...settings, showPreview: show });
  renderPreview();
}

function renderPreview(): void {
  const token = ++previewToken;
  previewEl.hidden = !(model && settings.showPreview);
  if (previewEl.hidden || !model) return;
  const close = h("button", { class: "iconbtn", title: "Hide preview (F3)", "aria-label": "Hide preview" });
  close.innerHTML = ui.close;
  close.addEventListener("click", () => void togglePreview(false));
  const body = h("div", { class: "pv-body" });
  const sel = list.selected();
  const one = sel.length === 1 ? sel[0] : null;
  previewEl.replaceChildren(h("header", {}, h("b", { title: one?.path ?? "" }, one ? baseName(one.path) : "Preview"), close), body);
  if (!one) {
    body.append(h("div", { class: "empty" }, sel.length ? `${plural(sel.length, "item")} selected · ${formatSize(sel.reduce((n, e) => n + model!.sizeOf(e), 0))}` : "Select a file to preview it."));
    return;
  }
  const facts = h("dl", { class: "kv" });
  const fact = (k: string, v: string | null | undefined) => v && facts.append(h("dt", {}, k), h("dd", {}, v));
  if (one.isDir) {
    const kids = model.childrenOf(one.path);
    fact("Folder", one.path);
    fact("Contains", plural(kids.length, "item"));
    fact("Size", formatSize(model.sizeOf(one)));
    body.append(facts);
    return;
  }
  fact("Size", formatSize(one.size));
  if (one.packed !== null) fact("Packed", formatSize(one.packed));
  fact("Modified", one.modified);
  fact("CRC32", one.crc);
  fact("Method", one.method);
  if (one.encrypted) fact("Encrypted", "Yes");
  const slot = h("div", {});
  body.append(slot, facts);

  const ext = one.path.slice(one.path.lastIndexOf(".") + 1).toLowerCase();
  const isImage = PREVIEW_IMAGE.includes(ext);
  if (!isImage && one.size > PREVIEW_PROBE_MAX) {
    slot.append(h("div", { class: "empty" }, "No preview for this file. Double-click to open it."));
    return;
  }
  const archive = model.listing.path;
  const load = async (ask: boolean) => {
    slot.replaceChildren(h("div", { class: "empty" }, "Loading preview…"));
    try {
      const data = ask
        ? await withPassword(archive, (pw) => api.previewFile(archive, one.path, one.size, pw))
        : await api.previewFile(archive, one.path, one.size, passwords.get(archive) ?? null);
      if (token !== previewToken) return;
      if (data.kind === "image" && data.dataUrl) slot.replaceChildren(h("img", { src: data.dataUrl, alt: baseName(one.path) }));
      else if (data.kind === "text" && data.text !== null)
        slot.replaceChildren(h("pre", {}, data.text), data.truncated ? h("small", { class: "hint" }, "Showing the first 256 KB.") : "");
      else slot.replaceChildren(h("div", { class: "empty" }, data.note ?? "No preview."));
    } catch (e) {
      if (token !== previewToken) return;
      if (isCmdError(e) && (e.kind === "passwordRequired" || e.kind === "wrongPassword")) {
        const unlock = h("button", { class: "btn small" }, "Enter password to preview");
        unlock.addEventListener("click", () => void load(true));
        slot.replaceChildren(h("div", { class: "empty" }, "This file is encrypted.", h("br"), unlock));
      } else if (!(isCmdError(e) && e.kind === "cancelled")) {
        slot.replaceChildren(h("div", { class: "empty" }, `Couldn't preview: ${errorText(e)}`));
      }
    }
  };
  if (one.encrypted && !passwords.has(archive)) {
    const unlock = h("button", { class: "btn small" }, "Enter password to preview");
    unlock.addEventListener("click", () => void load(true));
    slot.append(h("div", { class: "empty" }, "This file is encrypted.", h("br"), unlock));
    return;
  }
  void load(false);
}

// ------------------------------------------------------------ Explorer menu and "Open with"

/** Requests that arrive close together (one per selected file) are merged per action. */
const pendingRequests = new Map<ShellRequest["action"], string[]>();
let requestTimer = 0;

function queueRequest(r: ShellRequest): void {
  const paths = pendingRequests.get(r.action) ?? [];
  for (const p of r.paths) if (!paths.includes(p)) paths.push(p);
  pendingRequests.set(r.action, paths);
  window.clearTimeout(requestTimer);
  requestTimer = window.setTimeout(() => void flushRequests(), 450);
}

async function flushRequests(): Promise<void> {
  const batch = [...pendingRequests];
  pendingRequests.clear();
  for (const [action, paths] of batch) {
    try {
      await runRequest(action, paths);
    } catch (e) {
      if (!(isCmdError(e) && e.kind === "cancelled")) toast(`Couldn't do that: ${errorText(e)}`, "error");
    }
  }
}

async function runRequest(action: ShellRequest["action"], paths: string[]): Promise<void> {
  switch (action) {
    case "open": {
      const archives = paths.filter(looksLikeArchive);
      if (archives.length) return openArchive(archives[0]);
      return createFlow(paths);
    }
    case "add":
      return createFlow(paths);
    case "zip":
    case "7z":
      return quickCreate(paths, action);
    case "extract-here":
    case "extract-to":
      // Several archives at once go through one batch job with one summary.
      if (action === "extract-here" && paths.length > 1) return void (await api.startBatchExtract(paths, null, settings.overwrite));
      for (const p of paths) await extractNextTo(p, action === "extract-here");
      return;
    case "extract":
      await openArchive(paths[0]);
      if (model && model.listing.path === paths[0]) await extractFlow([]);
      return;
    case "scan":
      for (const p of paths) await scanFlow(p);
      return;
  }
}

/** "Compress to ZIP / 7z" from Explorer: no dialog, default settings, next to the files. */
async function quickCreate(sources: string[], format: "zip" | "7z"): Promise<void> {
  const dest = await api.suggestArchivePath(sources, FORMAT_EXT[format]);
  await api.startCreate({ dest, sources, format, level: settings.createLevel, password: null, encryptNames: false, volumeSize: null });
}

/** "Extract here (smart)" and "Extract to its own folder" from Explorer. */
async function extractNextTo(archive: string, smart: boolean): Promise<void> {
  let singleRoot = false;
  if (smart) {
    const listing = await withPassword(archive, (pw) => api.openArchive(archive, pw));
    singleRoot = new ArchiveModel(listing).singleRoot();
  }
  const dest = await api.extractTarget(archive, singleRoot);
  const run = (pw: string | null) => api.startExtract({ archive, dest, items: [], base: "", password: pw, overwrite: settings.overwrite });
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, { archive, run });
  if (settings.openFolderAfterExtract) openWhenDone.add(id);
}

// ------------------------------------------------------------ closing the window

/** How long to wait for stopped jobs to remove their unfinished files. */
const STOP_JOBS_MS = 5000;
let askingToClose = false;

async function closeRequested(event: { preventDefault(): void }): Promise<void> {
  if (jobPanel.runningCount() === 0) return;
  event.preventDefault();
  if (askingToClose) return;
  askingToClose = true;
  try {
    const running = jobPanel.running();
    const what = running.length === 1 ? `"${running[0].title}" is` : `${plural(running.length, "job")} are`;
    if (!(await confirm("Stop and close?", `${what} still running. Closing Riddle RAR stops the work.`, "Stop and close", true))) return;
    for (const job of jobPanel.running()) void api.cancelJob(job.id);
    const until = performance.now() + STOP_JOBS_MS;
    while (jobPanel.runningCount() > 0 && performance.now() < until) await new Promise((r) => window.setTimeout(r, 50));
    await getCurrentWindow().destroy();
  } finally {
    askingToClose = false;
  }
}

void getCurrentWindow().onCloseRequested(closeRequested);

// ------------------------------------------------------------ updates

const updateHooks: UpdateHooks = {
  busy: () => model !== null || jobPanel.runningCount() > 0 || document.querySelector(".modal-back") !== null,
  offer: (version, install) =>
    toast(`Riddle RAR ${version} is ready to install.`, "info", 0, { label: "Restart and update", run: install }),
  notify: (message, kind) => toast(message, kind, kind === "info" ? 8000 : 5000),
  portable: () => info?.portable ?? false,
  offerDownload: (version) =>
    toast(`Riddle RAR ${version} is out. Download the new portable zip to update.`, "info", 0, {
      label: "Open download page",
      run: () => void openUrl(RELEASES_URL),
    }),
};

// ------------------------------------------------------------ start screen

function renderRecent(): void {
  const box = $("#recent");
  if (!settings.recent.length) return box.replaceChildren();
  const clear = h("button", { class: "linkbtn" }, "Clear list");
  clear.addEventListener("click", async () => {
    settings = await api.forgetRecent(null);
    renderRecent();
  });
  const items = settings.recent.map((p) => {
    const x = h("button", { class: "iconbtn", title: "Remove from list", "aria-label": "Remove from list" });
    x.innerHTML = ui.close;
    x.addEventListener("click", async (e) => {
      e.stopPropagation();
      settings = await api.forgetRecent(p);
      renderRecent();
    });
    const li = h("li", { title: p }, h("span", { html: fileIcon(p, false) }), h("div", { class: "meta" }, h("b", {}, baseName(p)), h("small", {}, dirName(p))), x);
    li.addEventListener("click", () => void openArchive(p));
    return li;
  });
  box.replaceChildren(h("h2", {}, "Recent archives", clear), h("ul", {}, ...items));
}

// ------------------------------------------------------------ keyboard

window.addEventListener("keydown", (e) => {
  if (document.querySelector(".modal-back")) return;
  if (e.key === "Escape" && openMenu) return closeMenu();
  const typing = (e.target as HTMLElement).matches("input, textarea, select");
  const ctrl = e.ctrlKey || e.metaKey;
  const k = e.key.toLowerCase();
  if (ctrl && k === "o") return e.preventDefault(), void pickAndOpen();
  if (ctrl && k === "n") return e.preventDefault(), void createFlow([]);
  if (ctrl && k === "e" && model) return e.preventDefault(), void extractFlow();
  if (ctrl && k === "f" && model) return e.preventDefault(), searchInput.focus(), searchInput.select();
  if (ctrl && k === "w" && model) return e.preventDefault(), closeArchive();
  if (e.key === "F5" && model) return e.preventDefault(), void openArchive(model.listing.path, true);
  if (e.key === "F3") return e.preventDefault(), void togglePreview();
  if (ctrl && k === "i" && model) return e.preventDefault(), archiveInfoDialog(model, model.anyEncrypted || passwords.has(model.listing.path));
  if (typing) return;
  if (ctrl && k === "a" && model) return e.preventDefault(), list.selectAll();
  if ((e.key === "Backspace" || (e.altKey && e.key === "ArrowUp")) && model) return e.preventDefault(), goUp();
  if (e.key === "Delete" && model) return e.preventDefault(), void deleteFlow(list.selected());
  if (e.key === "F2" && model) {
    const sel = list.selected();
    if (sel.length === 1) return e.preventDefault(), void renameFlow(sel[0]);
  }
  if (e.key === "Escape" && model) return list.clearSelection();
});

// ------------------------------------------------------------ start up

async function boot(): Promise<void> {
  settings = await api.getSettings();
  await loadCustomThemes();
  applyTheme(settings.theme);
  renderRecent();
  updateToolbar();
  void api.sfxAvailable().then((ok) => (sfxOk = ok));
  const infoReady = api.appInfo().then((i) => {
    info = i;
    if (!i.enginePath) toast("The 7-Zip engine is missing, so archives can't be opened. Reinstall Riddle RAR.", "error", 15000);
  });
  void listen<ShellRequest>("external-request", (e) => queueRequest(e.payload));
  void listen<{ path: string }>("temp-file-changed", (e) => void tempFileChanged(e.payload.path));
  const startup = await api.takeStartupRequest();
  if (startup) queueRequest(startup);
  // Give an Explorer action a moment to open its archive or start its job, so
  // the update never cuts it off; it is offered as a button instead.
  if (settings.autoUpdate && !import.meta.env.DEV) window.setTimeout(() => void infoReady.then(() => updateApp(updateHooks)), startup ? 4000 : 1500);
}

void boot();
