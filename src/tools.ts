// Dialogs for the Tools menu: archive info, protect, convert, rename, and the
// reports from virus scan, damage check, checksums and benchmark.
import type { BatchReport, Benchmark, Checksums, CreateFormat, Health, Level, Overwrite, ScanReport, Settings } from "./api";
import type { ArchiveModel } from "./browser";
import { button, modal, passwordField, segmented } from "./dialogs";
import { ui } from "./icons";
import { baseName, formatSize, h, plural } from "./util";

/** Resolves with `value` from a footer button, or `null` when closed. */
function ask<T>(
  title: string,
  body: (close: (v: T | null) => void) => (Node | null)[],
  footer: (close: (v: T | null) => void) => Node[],
  wide = false,
): Promise<T | null> {
  return new Promise((resolve) => {
    let done = false;
    const close = (v: T | null) => {
      if (done) return;
      done = true;
      m.close();
      resolve(v);
    };
    const m = modal(title, body(close), footer(close), () => {
      if (!done) {
        done = true;
        resolve(null);
      }
    }, wide);
  });
}

function info(title: string, body: (Node | null)[], wide = false): void {
  void ask<never>(title, () => body, (close) => [button("Close", "primary", () => close(null))], wide);
}

function head(kind: "ok" | "bad" | "warn", icon: string, title: string, sub: string): HTMLElement {
  const el = h("div", { class: `result-head ${kind}` });
  el.innerHTML = icon;
  el.append(h("div", {}, h("b", {}, title), h("small", {}, sub)));
  return el;
}

function kv(rows: [string, string | null | undefined][]): HTMLElement {
  const dl = h("dl", { class: "kv" });
  for (const [k, v] of rows) if (v !== null && v !== undefined && v !== "") dl.append(h("dt", {}, k), h("dd", {}, v));
  return dl;
}

function copyRow(label: string, value: string): HTMLElement {
  const b = h("button", { class: "iconbtn", title: `Copy ${label}`, "aria-label": `Copy ${label}` });
  b.innerHTML = ui.copy;
  b.addEventListener("click", () => {
    void navigator.clipboard.writeText(value);
    b.innerHTML = ui.check;
    window.setTimeout(() => (b.innerHTML = ui.copy), 1200);
  });
  return h("div", { class: "field" }, h("span", { class: "label" }, label), h("div", { class: "copyrow" }, h("code", { class: "mono" }, value), b));
}

// ------------------------------------------------------------ archive info

export function archiveInfoDialog(model: ArchiveModel, encrypted: boolean): void {
  const l = model.listing;
  const packed = l.physicalSize;
  const ratio = model.totalSize ? `${Math.round((packed / model.totalSize) * 100)}% of the original size` : null;
  info(
    `About ${model.name}`,
    [
      kv([
        ["Location", l.path],
        ["Format", l.format.toUpperCase()],
        ["Method", l.method],
        ["Solid", l.solid ? "Yes, files are compressed together (smaller, slower to extract single files)" : "No"],
        ["Encrypted", encrypted ? "Yes (password protected)" : "No"],
        ["Contents", `${plural(model.fileCount, "file")}, ${plural(model.dirCount, "folder")}`],
        ["Unpacked size", formatSize(model.totalSize)],
        ["Archive size", formatSize(packed)],
        ["Ratio", ratio],
        ["Recovery data", l.hasRecovery ? "Yes, damage can be repaired (Tools > Check and repair)" : "None (Tools > Protect adds it)"],
        ["Can be changed", l.canModify ? "Yes" : "No, this format can only be opened and extracted"],
      ]),
      l.problems.length
        ? h("div", { class: "field" }, h("span", { class: "label" }, "Problems"), h("div", { class: "comment-box" }, l.problems.join("\n\n")))
        : null,
      l.comment ? h("div", { class: "field" }, h("span", { class: "label" }, "Comment"), h("div", { class: "comment-box" }, l.comment)) : null,
    ],
    true,
  );
}

// ------------------------------------------------------------ protect

export function protectDialog(name: string, percent: number): Promise<number | null> {
  const pct = segmented<string>(
    [1, 3, 5, 10, 20].map((n) => ({ value: String(n), label: `${n}%`, hint: n === 5 ? "Recommended" : undefined })),
    String([1, 3, 5, 10, 20].includes(percent) ? percent : 5),
    () => undefined,
  );
  return ask<number>(
    `Protect ${name}`,
    () => [
      h(
        "p",
        { class: "hint" },
        "Riddle RAR saves recovery data next to the archive as a .rrec file. If the archive is later damaged (bad disk, broken download), Check and repair uses it to rebuild the lost parts. Keep the .rrec file with the archive.",
      ),
      h("div", { class: "field" }, h("span", { class: "label" }, "How much recovery data"), pct.el),
      h("small", { class: "hint" }, "5% can repair about 5% of the archive being damaged, even in many places."),
    ],
    (close) => [button("Cancel", "", () => close(null)), button("Protect", "primary", () => close(Number(pct.get())), ui.shield)],
  );
}

// ------------------------------------------------------------ convert

export interface ConvertChoice {
  format: CreateFormat;
  level: Level;
  newPassword: string | null;
}

export function convertDialog(name: string, settings: Settings): Promise<ConvertChoice | null> {
  let format: CreateFormat = settings.createFormat;
  const pw = passwordField("New password (optional, 7z and ZIP)", undefined, true);
  const fmt = segmented<CreateFormat>(
    [
      { value: "7z", label: "7z", hint: "Smallest" },
      { value: "zip", label: "ZIP", hint: "Opens anywhere" },
      { value: "tar-zst", label: "TAR.ZST", hint: "Very fast" },
      { value: "tar-xz", label: "TAR.XZ", hint: "Linux" },
      { value: "tar-gz", label: "TAR.GZ", hint: "Classic" },
    ],
    format,
    (v) => {
      format = v;
      pw.input.disabled = !(v === "7z" || v === "zip");
    },
  );
  const level = segmented<Level>(
    [
      { value: "fast", label: "Fast" },
      { value: "balanced", label: "Smart" },
      { value: "smallest", label: "Smallest" },
    ],
    settings.createLevel === "store" ? "balanced" : settings.createLevel,
    () => undefined,
  );
  return ask<ConvertChoice>(
    `Convert ${name}`,
    () => [
      h("p", { class: "hint" }, "Makes a new archive next to this one in another format. The original stays as it is. Works with RAR too, so you can turn a RAR into a 7z or ZIP."),
      h("div", { class: "field" }, h("span", { class: "label" }, "New format"), fmt.el),
      h("div", { class: "field" }, h("span", { class: "label" }, "Compression"), level.el),
      pw.el,
    ],
    (close) => [
      button("Cancel", "", () => close(null)),
      button(
        "Convert",
        "primary",
        () => close({ format, level: level.get(), newPassword: (format === "7z" || format === "zip") && pw.input.value ? pw.input.value : null }),
        ui.convert,
      ),
    ],
    true,
  );
}

// ------------------------------------------------------------ rename

export function renameDialog(oldName: string, isDir: boolean): Promise<string | null> {
  const input = h("input", { class: "input", value: oldName, spellcheck: "false", autofocus: true });
  const err = h("small", { class: "hint" });
  /** The new name, `null` for "no change", or `undefined` when it isn't valid. */
  const pick = (): string | null | undefined => {
    const v = input.value.trim();
    if (!v || v === oldName) return null;
    if (/[\\/]/.test(v)) {
      err.textContent = "A name can't contain / or \\.";
      return undefined;
    }
    return v;
  };
  return ask<string>(
    isDir ? "Rename folder" : "Rename file",
    (close) => {
      input.addEventListener("keydown", (e) => {
        if (e.key !== "Enter") return;
        e.preventDefault();
        const v = pick();
        if (v !== undefined) close(v);
      });
      // Select the name without its extension, like Explorer does.
      requestAnimationFrame(() => {
        const dot = isDir ? -1 : oldName.lastIndexOf(".");
        input.setSelectionRange(0, dot > 0 ? dot : oldName.length);
      });
      return [h("div", { class: "field" }, h("label", {}, "New name"), input), err];
    },
    (close) => [
      button("Cancel", "", () => close(null)),
      button(
        "Rename",
        "primary",
        () => {
          const v = pick();
          if (v !== undefined) close(v);
        },
        ui.rename,
      ),
    ],
  );
}

// ------------------------------------------------------------ reports

export function healthDialog(archive: string, health: Health, onRepair: () => void, onTest: () => void): void {
  const name = baseName(archive);
  if (!health.hasRecord) {
    void ask<"test">(
      "No recovery data",
      () => [
        head("warn", ui.shield, `${name} has no recovery data`, "It can be tested for errors, but not repaired."),
        h("p", { class: "hint" }, "Use Tools > Protect on archives you want to keep safe. It adds a small .rrec file that can repair damage later."),
      ],
      (close) => [button("Close", "", () => close(null)), button("Test for errors", "primary", () => close("test"), ui.test)],
    ).then((v) => v === "test" && onTest());
    return;
  }
  if (health.damagedBlocks === 0 && !health.sizeChanged) {
    info("Archive is healthy", [head("ok", ui.test, `${name} is undamaged`, `All ${health.totalBlocks.toLocaleString()} blocks match the recovery data.`)]);
    return;
  }
  const pct = health.totalBlocks ? ((health.damagedBlocks / health.totalBlocks) * 100).toFixed(2) : "0";
  const what = `${plural(health.damagedBlocks, "damaged block")} (${pct}% of the archive)${health.sizeChanged ? ", and its size has changed" : ""}.`;
  if (health.repairable) {
    void ask<"repair">(
      "Archive is damaged",
      () => [
        head("warn", ui.repair, `${name} is damaged but can be repaired`, what),
        h("p", { class: "hint" }, "Repair writes a fixed copy next to it, named \"(repaired)\". The damaged file is not changed."),
      ],
      (close) => [button("Close", "", () => close(null)), button("Repair", "primary", () => close("repair"), ui.repair)],
    ).then((v) => v === "repair" && onRepair());
  } else {
    info("Archive is too damaged", [
      head("bad", ui.repair, `${name} is too damaged to repair`, what),
      h("p", { class: "hint" }, "There is more damage than the recovery data can fix. Try extracting what you can, or protect future archives with a bigger recovery size."),
    ]);
  }
}

export function scanDialog(path: string, report: ScanReport): void {
  const name = baseName(path);
  if (report.clean) {
    info("No threats found", [head("ok", ui.shield, `${name} is clean`, "Microsoft Defender found no threats."), kv([["Scanner", report.scanner]])]);
    return;
  }
  info("Threats found", [
    head("bad", ui.shield, `Microsoft Defender found threats in ${name}`, "Don't open or extract it unless you trust where it came from."),
    report.threats.length ? h("ul", { class: "threats" }, ...report.threats.map((t) => h("li", {}, t))) : null,
    h("p", { class: "hint" }, "Riddle RAR did not delete or move anything. Open Windows Security to quarantine or remove it."),
  ]);
}

export function checksumDialog(c: Checksums, label?: string): void {
  info(
    "Checksums",
    [
      kv([
        ["File", label ?? c.path],
        ["Size", `${formatSize(c.size)} (${c.size.toLocaleString()} bytes)`],
      ]),
      copyRow("CRC32", c.crc32),
      copyRow("SHA-256", c.sha256),
      h("small", { class: "hint" }, "Compare these with the values the download page lists to be sure the file wasn't changed or damaged."),
    ],
    true,
  );
}

export function benchmarkDialog(b: Benchmark): void {
  const mips = (n: number | null) => (n === null ? null : `${n.toLocaleString()} MIPS`);
  info("Benchmark", [
    head("ok", ui.gauge, b.ratingMips !== null ? `Overall rating: ${b.ratingMips.toLocaleString()} MIPS` : "Benchmark finished", "Higher is faster. Measured with the 7-Zip LZMA benchmark."),
    kv([
      ["Compressing", mips(b.compressMips)],
      ["Extracting", mips(b.decompressMips)],
      ["Threads", b.threads?.toString()],
      ["Processor", b.cpu],
    ]),
    h("details", { class: "advanced" }, h("summary", {}, "Full output"), h("pre", { class: "mono", style: "white-space:pre-wrap;user-select:text;margin:0" }, b.raw)),
  ]);
}

// ------------------------------------------------------------ batch

export interface BatchExtractChoice {
  /** null: each archive next to itself. */
  dest: string | null;
  overwrite: Overwrite;
}

export function batchExtractDialog(archives: string[], settings: Settings, pickFolder: () => Promise<string | null>): Promise<BatchExtractChoice | null> {
  let where: "beside" | "folder" = "beside";
  let folder: string | null = null;
  const folderLabel = h("small", { class: "hint" }, "No folder picked yet.");
  const pick = button("Choose folder…", "small", async () => {
    const f = await pickFolder();
    if (f) {
      folder = f;
      folderLabel.textContent = f;
      whereSeg.set("folder");
      where = "folder";
    }
  });
  const whereSeg = segmented<"beside" | "folder">(
    [
      { value: "beside", label: "Next to each archive", hint: "A folder per archive" },
      { value: "folder", label: "All into one folder", hint: "A subfolder per archive" },
    ],
    where,
    (v) => {
      where = v;
      if (v === "folder" && !folder) void pick.click();
    },
  );
  const ow = segmented<Overwrite>(
    [
      { value: "rename", label: "Keep both" },
      { value: "overwrite", label: "Replace" },
      { value: "skip", label: "Skip" },
    ],
    settings.overwrite,
    () => undefined,
  );
  const names = archives.slice(0, 30).map((a) => h("span", { class: "chip", title: a }, baseName(a)));
  return ask<BatchExtractChoice>(
    `Extract ${plural(archives.length, "archive")}`,
    () => [
      h("div", { class: "sources" }, ...names, archives.length > 30 ? h("span", { class: "chip" }, `+${archives.length - 30} more`) : null),
      h("div", { class: "field" }, h("span", { class: "label" }, "Where"), whereSeg.el, h("div", { style: "display:flex;gap:8px;align-items:center" }, pick, folderLabel)),
      h("div", { class: "field" }, h("span", { class: "label" }, "When files already exist"), ow.el),
      h("small", { class: "hint" }, "Locked archives are opened with your saved passwords. An archive that holds one main folder isn't wrapped in another."),
    ],
    (close) => [
      button("Cancel", "", () => close(null)),
      button("Extract all", "primary", () => {
        if (where === "folder" && !folder) return void pick.click();
        close({ dest: where === "folder" ? folder : null, overwrite: ow.get() });
      }, ui.extract),
    ],
    true,
  );
}

export function batchReportDialog(kind: "extract" | "test", report: BatchReport, openFolder: (path: string) => void): void {
  const verb = kind === "extract" ? "extracted" : "tested OK";
  const allOk = report.failed === 0;
  const warned = report.items.filter((it) => it.warning).length;
  const title = allOk
    ? warned
      ? `${plural(report.ok, "archive")} ${verb}, ${warned} with a warning`
      : `All ${plural(report.ok, "archive")} ${verb}`
    : `${report.ok} of ${report.items.length} ${verb}, ${report.failed} failed`;
  const items = report.items.map((it) => {
    const mark = h("span", { class: it.warning ? "warn" : it.ok ? "ok" : "bad" });
    mark.innerHTML = it.warning ? ui.info : it.ok ? ui.check : ui.close;
    const sub = it.warning ? it.warning : it.ok ? (it.output ? `→ ${it.output}` : it.usedSavedPassword ? "Opened with a saved password" : "") : (it.error ?? "Failed");
    const li = h("li", { title: it.archive }, mark, h("span", {}, baseName(it.archive)), sub ? h("small", {}, sub) : null);
    if (it.ok && it.output) {
      li.style.cursor = "pointer";
      li.addEventListener("click", () => openFolder(it.output!));
    }
    return li;
  });
  info(
    kind === "extract" ? "Batch extract finished" : "Batch test finished",
    [
      head(
        allOk && !warned ? "ok" : report.ok ? "warn" : "bad",
        kind === "extract" ? ui.extract : ui.test,
        title,
        [
          warned ? `${plural(warned, "archive")} incomplete or damaged: some files may be missing.` : "",
          allOk ? (warned ? "" : "No errors.") : "The archives marked in red were skipped.",
        ].filter(Boolean).join(" "),
      ),
      h("ul", { class: "batch-list" }, ...items),
      kind === "extract" && report.ok ? h("small", { class: "hint" }, "Click an archive to open the folder it went to.") : null,
    ],
    true,
  );
}
