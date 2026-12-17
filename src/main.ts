// Riddle-RAR UI entry point: wires the toolbar, browser, dialogs and jobs together.
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import { api, errorText, isCmdError, looksLikeArchive, type AppInfo, type Entry, type JobEvent, type Settings } from "./api";
import { ArchiveModel, FileList, FolderTree, parentOf } from "./browser";
import { aboutDialog, askPassword, choose, confirm, createDialog, extractDialog, PORTFOLIO_URL, settingsDialog } from "./dialogs";
import { fileIcon, ui } from "./icons";
import { JobPanel } from "./jobs";
import { applyTheme, BUILTIN_THEMES, customThemes, loadCustomThemes } from "./themes";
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
/** Extract jobs whose folder should open when they finish. */
const openWhenDone = new Set<number>();
/** Jobs to retry with a password if they fail for lack of one. */
const retryWithPassword = new Map<number, (pw: string) => Promise<number>>();
let draggingOut = false;

// ------------------------------------------------------------ elements

const listEl = $("#list");
const list = new FileList(listEl, {
  open: (e) => void openEntry(e),
  context: (ev, items) => showContextMenu(ev, items),
  selectionChanged: () => updateStatus(),
  dragOut: (items) => void dragOut(items),
});
const tree = new FolderTree($("#tree"), (dir) => navigate(dir));
new JobPanel($("#jobs"), (ev) => void jobFinished(ev), (p) => void openArchive(p));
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
iconButton("#btn-theme", ui.theme, () => showThemeMenu($("#btn-theme")));
iconButton("#btn-settings", ui.settings, () => void openSettings());
iconButton("#btn-about", ui.info, () => aboutDialog(info));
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

// ------------------------------------------------------------ toasts

function toast(message: string, kind: "ok" | "error" | "info" = "info", ms = 5000): void {
  const close = h("button", { class: "iconbtn", "aria-label": "Dismiss" });
  close.innerHTML = ui.close;
  const t = h("div", { class: `toast ${kind}`, role: kind === "error" ? "alert" : "status" }, h("div", { class: "msg" }, message), close);
  close.addEventListener("click", () => t.remove());
  $("#toasts").append(t);
  window.setTimeout(() => t.remove(), kind === "error" ? ms * 2 : ms);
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

async function openArchive(path: string, keepDir = false): Promise<void> {
  let password = passwords.get(path) ?? null;
  let wrong = false;
  for (;;) {
    try {
      setStatus(`Opening ${baseName(path)}…`);
      const listing = await api.openArchive(path, password);
      if (password) passwords.set(path, password);
      const prevDir = cwd;
      model = new ArchiveModel(listing);
      list.setModel(model);
      tree.setModel(model);
      query = "";
      searchInput.value = "";
      $("#start").hidden = true;
      $("#browser").hidden = false;
      void getCurrentWindow().setTitle(`${model.name} - Riddle-RAR`);
      navigate(keepDir && model.hasDir(prevDir) ? prevDir : "");
      renderChips();
      list.focus();
      settings = await api.getSettings();
      return;
    } catch (e) {
      if (isCmdError(e) && (e.kind === "passwordRequired" || e.kind === "wrongPassword")) {
        wrong = wrong || e.kind === "wrongPassword" || password !== null;
        const pw = await askPassword(baseName(path), wrong);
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
  void getCurrentWindow().setTitle("Riddle-RAR");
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
  if (l.method) out.push(h("span", { class: "chip", title: "Compression method" }, l.method.split(" ")[0]));
  if (l.solid) out.push(h("span", { class: "chip", title: "Solid archive: files are compressed together" }, "Solid"));
  if (model.anyEncrypted || passwords.has(l.path)) {
    const c = h("span", { class: "chip", title: "Password protected" });
    c.innerHTML = ui.lock;
    c.append("Encrypted");
    out.push(c);
  }
  if (!l.canModify) out.push(h("span", { class: "chip", title: "This format can be opened and extracted, not changed" }, "Read-only"));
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
async function openEntry(e: Entry): Promise<void> {
  if (!model) return;
  if (e.isDir) return navigate(e.path);
  try {
    setStatus(`Opening ${baseName(e.path)}…`);
    const archive = model.listing.path;
    const [path] = await withPassword(archive, (pw) => api.extractTemp(archive, [e.path], parentOf(e.path), pw));
    if (looksLikeArchive(path)) await openArchive(path);
    else openInSystem(path);
    updateStatus();
  } catch (err) {
    if (!(isCmdError(err) && err.kind === "cancelled")) toast(`Couldn't open ${baseName(e.path)}: ${errorText(err)}`, "error");
    updateStatus();
  }
}

/** Runs `fn`, asking for the archive password if needed and retrying. */
async function withPassword<T>(archive: string, fn: (pw: string | null) => Promise<T>): Promise<T> {
  let pw = passwords.get(archive) ?? null;
  let wrong = false;
  for (;;) {
    try {
      const r = await fn(pw);
      if (pw) passwords.set(archive, pw);
      return r;
    } catch (e) {
      if (isCmdError(e) && (e.kind === "passwordRequired" || e.kind === "wrongPassword")) {
        const next = await askPassword(baseName(archive), wrong || e.kind === "wrongPassword");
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
  retryWithPassword.set(id, run);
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
  retryWithPassword.set(id, run);
  if (settings.openFolderAfterExtract) openWhenDone.add(id);
}

async function createFlow(sources: string[]): Promise<void> {
  const choice = await createDialog(sources, settings);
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
  retryWithPassword.set(id, run);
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
  retryWithPassword.set(id, run);
}

async function testFlow(): Promise<void> {
  if (!model) return;
  const archive = model.listing.path;
  const run = (pw: string | null) => api.startTest(archive, pw);
  const id = await run(passwords.get(archive) ?? null);
  retryWithPassword.set(id, run);
}

async function jobFinished(ev: JobEvent): Promise<void> {
  const retry = retryWithPassword.get(ev.id);
  retryWithPassword.delete(ev.id);
  const wantOpen = openWhenDone.delete(ev.id);
  if (ev.state === "failed" && retry && (ev.errorKind === "passwordRequired" || ev.errorKind === "wrongPassword")) {
    const archive = model?.listing.path ?? "";
    const pw = await askPassword(baseName(archive), ev.errorKind === "wrongPassword");
    if (pw !== null) {
      passwords.set(archive, pw);
      const id = await retry(pw);
      retryWithPassword.set(id, retry);
      if (wantOpen) openWhenDone.add(id);
    }
    return;
  }
  if (ev.state === "done") {
    if (ev.kind === "test") toast(`${ev.title.replace(/^Testing /, "")} is OK. No errors found.`, "ok");
    if (ev.kind === "extract" && wantOpen && ev.output) openInSystem(ev.output);
    if (ev.kind === "create" && ev.output) toast(`Created ${baseName(ev.output)}`, "ok");
  } else if (ev.state === "failed") {
    toast(`${ev.title} failed: ${ev.error ?? "unknown error"}`, "error");
  }
  if ((ev.kind === "add" || ev.kind === "delete") && model && ev.archive === model.listing.path) {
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
    entries.push("sep", { label: "Delete", icon: ui.trash, kbd: "Del", disabled: !canModify, run: () => void deleteFlow(items) });
  } else {
    entries.push(
      { label: "Extract all…", icon: ui.extract, run: () => void extractFlow([]) },
      { label: "Add files here…", icon: ui.add, disabled: !canModify, run: () => void addFlow() },
      { label: "Select all", icon: ui.check, kbd: "Ctrl A", run: () => list.selectAll() },
    );
  }
  menu(ev.clientX, ev.clientY, entries);
}

async function setTheme(id: string): Promise<void> {
  applyTheme(id);
  settings = await api.saveSettings({ ...settings, theme: id });
}

async function showThemeMenu(anchor: HTMLElement): Promise<void> {
  await loadCustomThemes();
  const r = anchor.getBoundingClientRect();
  const items: MenuItem[] = BUILTIN_THEMES.map((t) => ({
    label: t.name,
    swatch: t.swatch[2],
    on: settings.theme === t.id,
    run: () => void setTheme(t.id),
  }));
  const custom = customThemes();
  if (custom.length) {
    items.push("sep", ...custom.map((t) => ({ label: t.name, icon: ui.theme, on: settings.theme === t.id, run: () => void setTheme(t.id) })));
  }
  items.push("sep", { label: "More theme options…", icon: ui.settings, run: () => void openSettings() });
  menu(r.right - 220, r.bottom + 6, items);
}

async function openSettings(): Promise<void> {
  await settingsDialog(settings, info, (s) => {
    void api.saveSettings(s).then((saved) => (settings = saved));
  });
}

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
  if (typing) return;
  if (ctrl && k === "a" && model) return e.preventDefault(), list.selectAll();
  if ((e.key === "Backspace" || (e.altKey && e.key === "ArrowUp")) && model) return e.preventDefault(), goUp();
  if (e.key === "Delete" && model) return e.preventDefault(), void deleteFlow(list.selected());
  if (e.key === "Escape" && model) return list.clearSelection();
});

// ------------------------------------------------------------ start up

async function boot(): Promise<void> {
  settings = await api.getSettings();
  await loadCustomThemes();
  applyTheme(settings.theme);
  renderRecent();
  updateToolbar();
  api.appInfo().then((i) => {
    info = i;
    if (!i.enginePath) toast("The 7-Zip engine is missing, so archives can't be opened. Reinstall Riddle-RAR.", "error", 15000);
  });
  const startup = await api.takeStartupFile();
  if (startup) {
    if (looksLikeArchive(startup)) await openArchive(startup);
    else await createFlow([startup]);
  }
}

void boot();
