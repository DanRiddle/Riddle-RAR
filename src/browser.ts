// Archive model, file list (virtualised, so 100k+ entries stay smooth) and
// folder tree.
import type { Entry, Listing } from "./api";
import { fileIcon, typeLabel, ui } from "./icons";
import { baseName, formatSize, h, ratio } from "./util";

export function parentOf(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

export class ArchiveModel {
  readonly children = new Map<string, Entry[]>();
  readonly dirSize = new Map<string, number>();
  readonly byPath = new Map<string, Entry>();
  fileCount = 0;
  dirCount = 0;
  totalSize = 0;
  anyEncrypted = false;

  constructor(readonly listing: Listing) {
    this.children.set("", []);
    for (const e of listing.entries) {
      this.byPath.set(e.path, e);
      if (e.isDir) {
        this.dirCount++;
        if (!this.children.has(e.path)) this.children.set(e.path, []);
      } else {
        this.fileCount++;
        this.totalSize += e.size;
        if (e.encrypted) this.anyEncrypted = true;
        // Folder sizes add up their files, so folders show a real size.
        let p = parentOf(e.path);
        for (;;) {
          this.dirSize.set(p, (this.dirSize.get(p) ?? 0) + e.size);
          if (p === "") break;
          p = parentOf(p);
        }
      }
    }
    for (const e of listing.entries) {
      const parent = parentOf(e.path);
      let list = this.children.get(parent);
      if (!list) {
        list = [];
        this.children.set(parent, list);
      }
      list.push(e);
    }
  }

  get name(): string {
    return baseName(this.listing.path);
  }

  childrenOf(dir: string): Entry[] {
    return this.children.get(dir) ?? [];
  }

  subdirs(dir: string): Entry[] {
    return this.childrenOf(dir)
      .filter((e) => e.isDir)
      .sort((a, b) => baseName(a.path).localeCompare(baseName(b.path), undefined, { numeric: true }));
  }

  hasDir(dir: string): boolean {
    return dir === "" || this.children.has(dir);
  }

  /** True when everything sits inside one top-level folder. */
  singleRoot(): boolean {
    const top = this.childrenOf("");
    return top.length === 1 && top[0].isDir;
  }

  sizeOf(e: Entry): number {
    return e.isDir ? (this.dirSize.get(e.path) ?? 0) : e.size;
  }

  search(query: string, limit = 5000): Entry[] {
    const q = query.toLowerCase();
    const out: Entry[] = [];
    for (const e of this.listing.entries) {
      if (baseName(e.path).toLowerCase().includes(q)) {
        out.push(e);
        if (out.length >= limit) break;
      }
    }
    return out;
  }
}

export type SortKey = "name" | "size" | "packed" | "ratio" | "modified" | "type";

const COLUMNS: { key: SortKey; label: string; num?: boolean }[] = [
  { key: "name", label: "Name" },
  { key: "size", label: "Size", num: true },
  { key: "packed", label: "Packed", num: true },
  { key: "ratio", label: "Ratio", num: true },
  { key: "modified", label: "Modified" },
  { key: "type", label: "Type" },
];

const ROW_H = 30;

export interface ListCallbacks {
  open(e: Entry): void;
  context(ev: MouseEvent, items: Entry[]): void;
  selectionChanged(): void;
  dragOut(items: Entry[]): void;
}

export class FileList {
  private rows: Entry[] = [];
  private model: ArchiveModel | null = null;
  private sortKey: SortKey = "name";
  private sortAsc = true;
  private sel = new Set<string>();
  private cursor = 0;
  private anchor = 0;
  private searchMode = false;
  private readonly head: HTMLElement;
  private readonly body: HTMLElement;
  private readonly note: HTMLElement;
  private dragStart: { x: number; y: number } | null = null;

  constructor(private readonly el: HTMLElement, private readonly cb: ListCallbacks) {
    el.tabIndex = 0;
    el.style.setProperty("--cols", "minmax(220px, 1fr) 96px 96px 64px 150px 130px");
    this.head = h("div", { class: "lhead", role: "row" });
    this.body = h("div", { class: "rows", role: "rowgroup" });
    this.note = h("div", { class: "empty-note" });
    el.append(this.head, this.body, this.note);
    el.addEventListener("scroll", () => this.paint());
    new ResizeObserver(() => this.paint()).observe(el);
    el.addEventListener("keydown", (e) => this.onKey(e));
    this.body.addEventListener("mousedown", (e) => this.onMouseDown(e));
    this.body.addEventListener("dblclick", (e) => {
      const i = this.indexAt(e);
      if (i >= 0) this.cb.open(this.rows[i]);
    });
    this.body.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      const i = this.indexAt(e);
      if (i >= 0 && !this.sel.has(this.rows[i].path)) this.selectOnly(i);
      this.cb.context(e, this.selected());
    });
    el.addEventListener("contextmenu", (e) => {
      if (e.defaultPrevented) return;
      e.preventDefault();
      this.clearSelection();
      this.cb.context(e, []);
    });
    window.addEventListener("mousemove", (e) => this.onMouseMove(e));
    window.addEventListener("mouseup", () => (this.dragStart = null));
    this.renderHead();
  }

  setModel(model: ArchiveModel | null): void {
    this.model = model;
  }

  show(entries: Entry[], searchMode: boolean, keepSelection = false): void {
    this.searchMode = searchMode;
    this.rows = entries.slice();
    this.sortRows();
    if (!keepSelection) {
      this.sel.clear();
      this.cursor = 0;
      this.anchor = 0;
      this.el.scrollTop = 0;
    } else {
      const present = new Set(this.rows.map((r) => r.path));
      for (const p of [...this.sel]) if (!present.has(p)) this.sel.delete(p);
    }
    this.note.textContent = entries.length
      ? ""
      : searchMode
        ? "No files match your search."
        : "This folder is empty.";
    this.body.style.height = `${this.rows.length * ROW_H + 8}px`;
    this.paint();
    this.cb.selectionChanged();
  }

  selected(): Entry[] {
    return this.rows.filter((r) => this.sel.has(r.path));
  }

  selectAll(): void {
    this.rows.forEach((r) => this.sel.add(r.path));
    this.paint();
    this.cb.selectionChanged();
  }

  clearSelection(): void {
    this.sel.clear();
    this.paint();
    this.cb.selectionChanged();
  }

  focus(): void {
    this.el.focus();
  }

  selectPath(path: string): void {
    const i = this.rows.findIndex((r) => r.path === path);
    if (i >= 0) {
      this.selectOnly(i);
      this.scrollTo(i);
    }
  }

  private renderHead(): void {
    this.head.replaceChildren(
      ...COLUMNS.map((c) => {
        const sorted = c.key === this.sortKey;
        const cell = h(
          "div",
          { class: `${c.num ? "num" : ""} ${sorted ? "sorted" : ""}`, role: "columnheader" },
          c.label,
          sorted ? h("span", { class: "arrow" }, this.sortAsc ? "▲" : "▼") : null,
        );
        cell.addEventListener("click", () => {
          if (this.sortKey === c.key) this.sortAsc = !this.sortAsc;
          else {
            this.sortKey = c.key;
            this.sortAsc = c.key === "name" || c.key === "type";
          }
          this.renderHead();
          this.sortRows();
          this.paint();
        });
        return cell;
      }),
    );
  }

  private sortRows(): void {
    const m = this.model;
    const dir = this.sortAsc ? 1 : -1;
    const name = (e: Entry) => baseName(e.path);
    const cmpName = (a: Entry, b: Entry) => name(a).localeCompare(name(b), undefined, { numeric: true, sensitivity: "base" });
    const key = this.sortKey;
    const val = (e: Entry): number | string => {
      switch (key) {
        case "size":
          return m ? m.sizeOf(e) : e.size;
        case "packed":
          return e.packed ?? -1;
        case "ratio":
          return e.packed && e.size ? e.packed / e.size : 2;
        case "modified":
          return e.modified ?? "";
        case "type":
          return typeLabel(name(e), e.isDir);
        default:
          return "";
      }
    };
    this.rows.sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
      if (key === "name") return cmpName(a, b) * dir;
      const va = val(a);
      const vb = val(b);
      const c = typeof va === "number" && typeof vb === "number" ? va - vb : String(va).localeCompare(String(vb));
      return (c || cmpName(a, b)) * dir;
    });
  }

  private paint(): void {
    const top = this.el.scrollTop;
    const height = this.el.clientHeight;
    const first = Math.max(0, Math.floor(top / ROW_H) - 6);
    const last = Math.min(this.rows.length, Math.ceil((top + height) / ROW_H) + 6);
    const frag = document.createDocumentFragment();
    for (let i = first; i < last; i++) frag.append(this.renderRow(i));
    this.body.replaceChildren(frag);
  }

  private renderRow(i: number): HTMLElement {
    const e = this.rows[i];
    const nm = baseName(e.path);
    const m = this.model;
    const size = m ? m.sizeOf(e) : e.size;
    const nameCell = h("div", { class: "name" });
    nameCell.insertAdjacentHTML("beforeend", fileIcon(nm, e.isDir));
    const label = h("span", {}, nm);
    if (this.searchMode) {
      const where = e.path.includes("/") ? e.path.slice(0, e.path.lastIndexOf("/")) : "";
      label.append(h("small", {}, where ? `in ${where}` : "at top level"));
    }
    nameCell.append(label);
    if (e.encrypted) {
      const lock = h("span", { class: "lockmark", title: "Encrypted" });
      lock.innerHTML = ui.lock;
      nameCell.append(lock);
    }
    const row = h(
      "div",
      {
        class: `row${this.sel.has(e.path) ? " sel" : ""}${i === this.cursor ? " cursor" : ""}`,
        role: "row",
        "data-i": i,
        title: e.path,
      },
      nameCell,
      h("div", { class: "num" }, e.isDir && !size ? "" : formatSize(size)),
      h("div", { class: "num" }, e.isDir ? "" : formatSize(e.packed)),
      h("div", { class: "num" }, e.isDir ? "" : ratio(e.size, e.packed)),
      h("div", { class: "dim" }, e.modified ? e.modified.slice(0, 16) : ""),
      h("div", { class: "dim" }, typeLabel(nm, e.isDir)),
    );
    row.style.top = `${i * ROW_H + 4}px`;
    return row;
  }

  private indexAt(e: MouseEvent): number {
    const row = (e.target as HTMLElement).closest<HTMLElement>(".row");
    return row ? Number(row.dataset.i) : -1;
  }

  private selectOnly(i: number): void {
    this.sel.clear();
    if (this.rows[i]) this.sel.add(this.rows[i].path);
    this.cursor = i;
    this.anchor = i;
    this.paint();
    this.cb.selectionChanged();
  }

  private selectRange(i: number, additive: boolean): void {
    if (!additive) this.sel.clear();
    const [a, b] = this.anchor < i ? [this.anchor, i] : [i, this.anchor];
    for (let k = a; k <= b; k++) this.sel.add(this.rows[k].path);
    this.cursor = i;
    this.paint();
    this.cb.selectionChanged();
  }

  private onMouseDown(e: MouseEvent): void {
    if (e.button !== 0) return;
    // Stop the browser from starting a text selection on shift-click and drags.
    e.preventDefault();
    const i = this.indexAt(e);
    this.el.focus();
    if (i < 0) {
      this.clearSelection();
      return;
    }
    const path = this.rows[i].path;
    if (e.shiftKey) this.selectRange(i, e.ctrlKey || e.metaKey);
    else if (e.ctrlKey || e.metaKey) {
      if (this.sel.has(path)) this.sel.delete(path);
      else this.sel.add(path);
      this.cursor = i;
      this.anchor = i;
      this.paint();
      this.cb.selectionChanged();
    } else if (!this.sel.has(path)) this.selectOnly(i);
    else {
      this.cursor = i;
      this.anchor = i;
    }
    this.dragStart = { x: e.clientX, y: e.clientY };
  }

  private onMouseMove(e: MouseEvent): void {
    if (!this.dragStart || !(e.buttons & 1)) return;
    if (Math.abs(e.clientX - this.dragStart.x) + Math.abs(e.clientY - this.dragStart.y) < 8) return;
    this.dragStart = null;
    const items = this.selected();
    if (items.length) this.cb.dragOut(items);
  }

  private scrollTo(i: number): void {
    const top = i * ROW_H;
    const headH = 30;
    if (top < this.el.scrollTop) this.el.scrollTop = top;
    else if (top + ROW_H + headH > this.el.scrollTop + this.el.clientHeight)
      this.el.scrollTop = top + ROW_H + headH - this.el.clientHeight + 8;
  }

  private onKey(e: KeyboardEvent): void {
    if (!this.rows.length) return;
    const move = (to: number) => {
      to = Math.max(0, Math.min(this.rows.length - 1, to));
      if (e.shiftKey) this.selectRange(to, false);
      else this.selectOnly(to);
      this.scrollTo(to);
      e.preventDefault();
    };
    const page = Math.max(1, Math.floor(this.el.clientHeight / ROW_H) - 2);
    switch (e.key) {
      case "ArrowDown":
        return move(this.cursor + 1);
      case "ArrowUp":
        return move(this.cursor - 1);
      case "PageDown":
        return move(this.cursor + page);
      case "PageUp":
        return move(this.cursor - page);
      case "Home":
        return move(0);
      case "End":
        return move(this.rows.length - 1);
      case "Enter":
        if (this.rows[this.cursor]) this.cb.open(this.rows[this.cursor]);
        e.preventDefault();
        return;
      default:
        // Type-to-find: jump to the next name starting with the typed letter.
        if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && e.key !== " ") {
          const k = e.key.toLowerCase();
          for (let n = 1; n <= this.rows.length; n++) {
            const i = (this.cursor + n) % this.rows.length;
            if (baseName(this.rows[i].path).toLowerCase().startsWith(k)) {
              move(i);
              break;
            }
          }
        }
    }
  }
}

export class FolderTree {
  private expanded = new Set<string>([""]);
  private model: ArchiveModel | null = null;
  private active = "";

  constructor(private readonly el: HTMLElement, private readonly navigate: (dir: string) => void) {}

  setModel(model: ArchiveModel | null): void {
    this.model = model;
    this.expanded = new Set([""]);
    this.render();
  }

  setActive(dir: string): void {
    this.active = dir;
    this.expanded.add(dir);
    let p = dir;
    while (p) {
      p = parentOf(p);
      this.expanded.add(p);
    }
    this.render();
    this.el.querySelector(".tnode.active")?.scrollIntoView({ block: "nearest" });
  }

  private render(): void {
    const m = this.model;
    if (!m) {
      this.el.replaceChildren();
      return;
    }
    const frag = document.createDocumentFragment();
    const add = (dir: string, label: string, depth: number) => {
      const subs = m.subdirs(dir);
      const open = this.expanded.has(dir);
      const node = h("div", {
        class: `tnode${dir === this.active ? " active" : ""}${open ? " open" : ""}`,
        role: "treeitem",
        title: dir || m.name,
      });
      node.style.paddingLeft = `${4 + depth * 14}px`;
      const twist = h("span", { class: "twist" });
      if (subs.length) twist.innerHTML = ui.chevron;
      twist.addEventListener("click", (e) => {
        e.stopPropagation();
        if (open) this.expanded.delete(dir);
        else this.expanded.add(dir);
        this.render();
      });
      node.append(twist);
      node.insertAdjacentHTML("beforeend", depth === 0 ? fileIcon(label, false).replace("k-file", "k-archive") : fileIcon("", true));
      node.append(h("span", { class: "label" }, label));
      node.addEventListener("click", () => {
        this.expanded.add(dir);
        this.navigate(dir);
      });
      frag.append(node);
      if (open) for (const s of subs) add(s.path, baseName(s.path), depth + 1);
    };
    add("", m.name, 0);
    this.el.replaceChildren(frag);
  }
}
