// Modal dialogs: password, extract, create, settings, about, confirm.
// The Tools dialogs (info, protect, convert, results) live in tools.ts.
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { api, errorText, FORMAT_EXT, type AppInfo, type CreateFormat, type Level, type Overwrite, type Settings } from "./api";
import { ui } from "./icons";
import { applyTheme, BUILTIN_THEMES, customThemes, loadCustomThemes } from "./themes";
import { baseName, h, passwordStrength, plural } from "./util";
import appIcon from "./assets/app-icon.png";
import riddleLogo from "./assets/riddle-coding-logo.png";

export const PORTFOLIO_URL = "https://riddlecoding.com";
export const REPO_URL = "https://github.com/DanRiddle/Riddle-RAR";
export const DONATE_URL = "https://ko-fi.com/dantheman7777";

export interface ModalHandle {
  close(): void;
  root: HTMLElement;
}

/** Opens a modal. Escape or a click on the backdrop calls `onCancel`. */
export function modal(title: string, body: (Node | null)[], footer: Node[], onCancel: () => void, wide = false): ModalHandle {
  const closeBtn = h("button", { class: "iconbtn", title: "Close", "aria-label": "Close" });
  closeBtn.innerHTML = ui.close;
  const box = h(
    "div",
    { class: `modal${wide ? " wide" : ""}`, role: "dialog", "aria-modal": "true", "aria-label": title },
    h("header", {}, h("h2", {}, title), closeBtn),
    h("div", { class: "body" }, ...body),
    footer.length ? h("footer", {}, ...footer) : null,
  );
  const back = h("div", { class: "modal-back" }, box);
  const prevFocus = document.activeElement as HTMLElement | null;
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      cancel();
    }
  };
  const handle: ModalHandle = {
    root: box,
    close() {
      back.remove();
      document.removeEventListener("keydown", onKey, true);
      prevFocus?.focus();
    },
  };
  const cancel = () => {
    handle.close();
    onCancel();
  };
  closeBtn.addEventListener("click", cancel);
  back.addEventListener("mousedown", (e) => {
    if (e.target === back) cancel();
  });
  document.addEventListener("keydown", onKey, true);
  document.body.append(back);
  requestAnimationFrame(() => {
    const first = box.querySelector<HTMLElement>("[autofocus], input:not([type=hidden]), select, .btn.primary");
    first?.focus();
  });
  return handle;
}

export function button(label: string, cls: string, onclick: () => void, icon?: string): HTMLButtonElement {
  const b = h("button", { class: `btn ${cls}`, type: "button" });
  if (icon) b.insertAdjacentHTML("beforeend", icon);
  b.append(label);
  b.addEventListener("click", onclick);
  return b;
}

export function segmented<T extends string>(options: { value: T; label: string; hint?: string }[], value: T, onChange: (v: T) => void) {
  const wrap = h("div", { class: "seg", role: "radiogroup" });
  let cur = value;
  const render = () => {
    wrap.replaceChildren(
      ...options.map((o) => {
        const b = h("button", { type: "button", class: o.value === cur ? "on" : "", role: "radio", "aria-checked": o.value === cur ? "true" : "false" }, o.label, o.hint ? h("small", {}, o.hint) : null);
        b.addEventListener("click", () => {
          cur = o.value;
          render();
          onChange(cur);
        });
        return b;
      }),
    );
  };
  render();
  return { el: wrap, get: () => cur, set: (v: T) => ((cur = v), render()) };
}

export function passwordField(label: string, onEnter?: () => void, withMeter = false) {
  const input = h("input", { class: "input", type: "password", autocomplete: "off", spellcheck: "false" });
  const eye = h("button", { class: "iconbtn", type: "button", title: "Show password", "aria-label": "Show password" });
  eye.innerHTML = ui.eye;
  eye.addEventListener("click", () => (input.type = input.type === "password" ? "text" : "password"));
  if (onEnter) input.addEventListener("keydown", (e) => e.key === "Enter" && onEnter());
  const meter = h("div", { class: "meter", "data-score": "0" }, h("i"), h("i"), h("i"), h("i"), h("span"));
  if (withMeter) {
    input.addEventListener("input", () => {
      const s = passwordStrength(input.value);
      meter.dataset.score = String(s.score);
      meter.querySelector("span")!.textContent = s.label;
    });
  }
  const el = h("div", { class: "field" }, h("label", {}, label), h("div", { class: "row-input" }, input, eye), withMeter ? meter : null);
  return { el, input };
}

// ------------------------------------------------------------ simple dialogs

export function askPassword(archiveName: string, wrong: boolean): Promise<string | null> {
  return new Promise((resolve) => {
    let done = false;
    const finish = (v: string | null) => {
      if (done) return;
      done = true;
      m.close();
      resolve(v);
    };
    const pw = passwordField("Password", () => finish(pw.input.value));
    const m = modal(
      wrong ? "Wrong password, try again" : "Password needed",
      [h("p", { class: "hint" }, `${archiveName} is encrypted. Enter its password to continue.`), pw.el],
      [button("Cancel", "", () => finish(null)), button("Unlock", "primary", () => finish(pw.input.value))],
      () => {
        if (!done) {
          done = true;
          resolve(null);
        }
      },
    );
  });
}

export function confirm(title: string, text: string, okLabel: string, danger = false): Promise<boolean> {
  return new Promise((resolve) => {
    let done = false;
    const finish = (v: boolean) => {
      if (done) return;
      done = true;
      m.close();
      resolve(v);
    };
    const m = modal(
      title,
      [h("p", { class: "hint", style: "font-size:13px;color:var(--text)" }, text)],
      [button("Cancel", "", () => finish(false)), button(okLabel, danger ? "primary danger" : "primary", () => finish(true))],
      () => {
        if (!done) {
          done = true;
          resolve(false);
        }
      },
    );
  });
}

export function choose<T extends string>(title: string, text: string, options: { value: T; label: string; primary?: boolean }[]): Promise<T | null> {
  return new Promise((resolve) => {
    let done = false;
    const finish = (v: T | null) => {
      if (done) return;
      done = true;
      m.close();
      resolve(v);
    };
    const m = modal(
      title,
      [h("p", { class: "hint", style: "font-size:13px;color:var(--text)" }, text)],
      [button("Cancel", "", () => finish(null)), ...options.map((o) => button(o.label, o.primary ? "primary" : "", () => finish(o.value)))],
      () => {
        if (!done) {
          done = true;
          resolve(null);
        }
      },
    );
  });
}

// ------------------------------------------------------------ extract

export interface ExtractChoice {
  dest: string;
  onlySelected: boolean;
  overwrite: Overwrite;
  openAfter: boolean;
}

export async function extractDialog(opts: {
  archive: string;
  singleRoot: boolean;
  selectedCount: number;
  settings: Settings;
}): Promise<ExtractChoice | null> {
  const smart = await api.extractTarget(opts.archive, opts.singleRoot);
  const here = await api.extractTarget(opts.archive, true);
  return new Promise((resolve) => {
    let done = false;
    const destInput = h("input", { class: "input", value: smart, spellcheck: "false" });
    const radios: Record<string, HTMLInputElement> = {};
    const radio = (value: string, title: string, sub: string, checked: boolean) => {
      const r = h("input", { type: "radio", name: "dest", value, checked });
      radios[value] = r;
      r.addEventListener("change", () => {
        if (value === "smart") destInput.value = smart;
        if (value === "here") destInput.value = here;
        if (value === "custom") destInput.focus();
      });
      return h("label", {}, r, h("span", {}, h("b", {}, title), h("small", {}, sub)));
    };
    const browse = button("Browse…", "", async () => {
      const dir = await openDialog({ directory: true, title: "Extract to folder", defaultPath: here });
      if (typeof dir === "string") {
        destInput.value = dir;
        if (radios.custom) radios.custom.checked = true;
      }
    });
    destInput.addEventListener("input", () => {
      if (radios.custom) radios.custom.checked = true;
    });
    const overwrite = segmented<Overwrite>(
      [
        { value: "rename", label: "Keep both" },
        { value: "overwrite", label: "Replace" },
        { value: "skip", label: "Skip" },
      ],
      opts.settings.overwrite,
      () => undefined,
    );
    const scope = segmented<"all" | "sel">(
      [
        { value: "all", label: "All files" },
        { value: "sel", label: `Selected (${opts.selectedCount})` },
      ],
      opts.selectedCount ? "sel" : "all",
      () => undefined,
    );
    const openAfter = h("input", { type: "checkbox", checked: opts.settings.openFolderAfterExtract });
    const finish = (ok: boolean) => {
      if (done) return;
      done = true;
      m.close();
      resolve(
        ok && destInput.value.trim()
          ? { dest: destInput.value.trim(), onlySelected: scope.get() === "sel", overwrite: overwrite.get(), openAfter: openAfter.checked }
          : null,
      );
    };
    destInput.addEventListener("keydown", (e) => e.key === "Enter" && finish(true));
    const m = modal(
      `Extract ${baseName(opts.archive)}`,
      [
        h(
          "div",
          { class: "radio-list" },
          radio("smart", opts.singleRoot ? "Next to the archive" : `Into a new folder "${baseName(smart)}"`, opts.singleRoot ? "The archive already has one main folder, so no extra folder is made" : smart, true),
          opts.singleRoot ? null : radio("here", "Next to the archive", here, false),
          radio("custom", "Somewhere else", "Type a path or browse", false),
        ),
        h("div", { class: "field" }, h("label", {}, "Destination"), h("div", { class: "row-input" }, destInput, browse)),
        opts.selectedCount ? h("div", { class: "field" }, h("span", { class: "label" }, "What to extract"), scope.el) : null,
        h("div", { class: "field" }, h("span", { class: "label" }, "If a file already exists"), overwrite.el),
        h("label", { class: "check" }, openAfter, "Open the folder when done"),
      ],
      [button("Cancel", "", () => finish(false)), button("Extract", "primary", () => finish(true), ui.extract)],
      () => {
        if (!done) {
          done = true;
          resolve(null);
        }
      },
    );
  });
}

// ------------------------------------------------------------ create

export interface CreateChoice {
  dest: string;
  sources: string[];
  format: CreateFormat;
  level: Level;
  password: string | null;
  encryptNames: boolean;
  volumeSize: number | null;
  /** Make a self-extracting .exe (7z only). */
  sfx: boolean;
}

const FORMATS: { value: CreateFormat; label: string; hint: string }[] = [
  { value: "7z", label: "7z", hint: "Smallest" },
  { value: "zip", label: "ZIP", hint: "Opens anywhere" },
  { value: "tar-zst", label: "TAR.ZST", hint: "Very fast" },
  { value: "tar-xz", label: "TAR.XZ", hint: "Linux" },
  { value: "tar-gz", label: "TAR.GZ", hint: "Classic" },
  { value: "tar", label: "TAR", hint: "No compression" },
];

const VOLUMES: { value: string; label: string; bytes: number | null }[] = [
  { value: "none", label: "Don't split", bytes: null },
  { value: "100m", label: "100 MB", bytes: 100 * 1024 * 1024 },
  { value: "700m", label: "700 MB (CD)", bytes: 700 * 1024 * 1024 },
  { value: "2g", label: "2 GB", bytes: 2 * 1024 ** 3 },
  { value: "4g", label: "4 GB (FAT32)", bytes: 4 * 1024 ** 3 - 1 },
];

export function replaceExt(path: string, ext: string): string {
  const name = baseName(path);
  const dir = path.slice(0, path.length - name.length);
  const known = [...Object.values(FORMAT_EXT), "exe"].sort((a, b) => b.length - a.length);
  const lower = name.toLowerCase();
  const hit = known.find((e) => lower.endsWith(`.${e}`));
  const stem = hit ? name.slice(0, name.length - hit.length - 1) : name;
  return `${dir}${stem}.${ext}`;
}

export async function createDialog(initialSources: string[], settings: Settings): Promise<CreateChoice | null> {
  let sources = initialSources.slice();
  let format: CreateFormat = settings.createFormat;
  const canSfx = await api.sfxAvailable();
  const dest = h("input", { class: "input", spellcheck: "false" });
  if (sources.length) dest.value = await api.suggestArchivePath(sources, FORMAT_EXT[format]);

  return new Promise((resolve) => {
    let done = false;
    const srcBox = h("div", { class: "sources" });
    const srcLabel = h("span", { class: "label" });
    const renderSources = () => {
      srcLabel.textContent = `Files to add (${plural(sources.length, "item")})`;
      srcBox.replaceChildren(
        ...(sources.length
          ? sources.slice(0, 40).map((s) => h("span", { class: "chip", title: s }, baseName(s)))
          : [h("span", { class: "hint" }, "No files yet. Add files or a folder.")]),
        ...(sources.length > 40 ? [h("span", { class: "chip" }, `+${sources.length - 40} more`)] : []),
      );
      createBtn.disabled = !sources.length;
    };
    const addPaths = async (dirs: boolean) => {
      const picked = await openDialog({ multiple: true, directory: dirs, title: dirs ? "Add folders" : "Add files" });
      const list = Array.isArray(picked) ? picked : picked ? [picked] : [];
      const fresh = list.filter((p) => !sources.includes(p));
      if (!fresh.length) return;
      const wasEmpty = !sources.length;
      sources = sources.concat(fresh);
      if (wasEmpty || !dest.value) dest.value = await api.suggestArchivePath(sources, destExt());
      renderSources();
    };

    const pw = passwordField("Password (optional)", undefined, true);
    const encNames = h("input", { type: "checkbox", checked: true });
    const encRow = h("label", { class: "check" }, encNames, "Also hide file names (7z only)");
    const pwNote = h("p", { class: "hint" });
    const volume = h("select", { class: "input" }, ...VOLUMES.map((v) => h("option", { value: v.value }, v.label)));
    const sfx = h("input", { type: "checkbox" });
    const sfxRow = h(
      "label",
      { class: "check", title: "A self-extracting archive is an .exe that unpacks itself on any Windows PC, no archiver needed" },
      sfx,
      "Self-extracting .exe (SFX, 7z only)",
    );
    const wantSfx = () => canSfx && format === "7z" && sfx.checked;
    const destExt = () => (wantSfx() ? "exe" : FORMAT_EXT[format]);
    sfx.addEventListener("change", () => {
      if (dest.value) dest.value = replaceExt(dest.value, destExt());
      volume.disabled = wantSfx() || !(format === "7z" || format === "zip");
    });

    const syncFormat = () => {
      const canPw = format === "7z" || format === "zip";
      pw.input.disabled = !canPw;
      encNames.disabled = format !== "7z";
      encRow.style.opacity = format === "7z" ? "1" : ".5";
      pwNote.textContent = canPw
        ? format === "zip"
          ? "ZIP uses AES-256. File names stay visible in ZIP."
          : "7z uses AES-256 encryption."
        : "TAR formats can't be password protected. Pick 7z or ZIP for a password.";
      sfx.disabled = !canSfx || format !== "7z";
      sfxRow.style.opacity = canSfx && format === "7z" ? "1" : ".5";
      volume.disabled = wantSfx() || !(format === "7z" || format === "zip");
      if (dest.value) dest.value = replaceExt(dest.value, destExt());
    };
    const fmt = segmented(FORMATS, format, (v) => {
      format = v;
      syncFormat();
    });
    const level = segmented<Level>(
      [
        { value: "fast", label: "Fast", hint: "Quickest" },
        { value: "balanced", label: "Balanced", hint: "Recommended" },
        { value: "smallest", label: "Smallest", hint: "Slowest" },
        { value: "store", label: "Store", hint: "No compression" },
      ],
      settings.createLevel,
      () => undefined,
    );
    const browse = button("Browse…", "", async () => {
      const p = await saveDialog({
        title: "Save archive as",
        defaultPath: dest.value || undefined,
        filters: [{ name: destExt().toUpperCase(), extensions: [destExt().split(".").pop()!] }],
      });
      if (p) dest.value = replaceExt(p, destExt());
    });

    const finish = async (ok: boolean) => {
      if (done) return;
      if (ok) {
        const d = dest.value.trim();
        if (!d || !sources.length) return;
        const kind = await api.pathKind(d);
        if (kind.exists && !(await confirm("Replace archive?", `${baseName(d)} already exists. Replace it with the new archive?`, "Replace", true))) return;
      }
      done = true;
      m.close();
      if (!ok) return resolve(null);
      const canPw = format === "7z" || format === "zip";
      const vol = VOLUMES.find((v) => v.value === volume.value)?.bytes ?? null;
      resolve({
        dest: dest.value.trim(),
        sources,
        format,
        level: level.get(),
        password: canPw && pw.input.value ? pw.input.value : null,
        encryptNames: format === "7z" && encNames.checked,
        volumeSize: canPw && !wantSfx() ? vol : null,
        sfx: wantSfx(),
      });
    };
    const createBtn = button("Create", "primary", () => void finish(true), ui.create);

    const m = modal(
      "Create archive",
      [
        h("div", { class: "field" }, srcLabel, srcBox, h("div", { style: "display:flex;gap:8px" }, button("Add files…", "small", () => void addPaths(false), ui.add), button("Add folder…", "small", () => void addPaths(true), ui.add))),
        h("div", { class: "field" }, h("label", {}, "Save as"), h("div", { class: "row-input" }, dest, browse)),
        h("div", { class: "field" }, h("span", { class: "label" }, "Format"), fmt.el),
        h("div", { class: "field" }, h("span", { class: "label" }, "Compression"), level.el),
        h(
          "details",
          { class: "advanced" },
          h("summary", {}, "Password, splitting and self-extracting"),
          h("div", { style: "display:grid;gap:14px" }, pw.el, encRow, pwNote, h("div", { class: "field" }, h("label", {}, "Split into parts"), volume), sfxRow),
        ),
      ],
      [button("Cancel", "", () => void finish(false)), createBtn],
      () => {
        if (!done) {
          done = true;
          resolve(null);
        }
      },
      true,
    );
    renderSources();
    syncFormat();
  });
}

// ------------------------------------------------------------ settings

/** Reads preview colours out of a custom theme's CSS. */
function swatchOf(css: string): [string, string, string, string] {
  const pick = (name: string, fallback: string) => {
    const v = css.match(new RegExp(`--${name}\\s*:\\s*([^;]+);`))?.[1].trim();
    // Only plain colour values go into the preview's style attribute.
    return v && /^[#a-zA-Z0-9(),.%\s-]+$/.test(v) ? v : fallback;
  };
  return [pick("bg", "#888"), pick("bg-elev", "#aaa"), pick("accent", "#ccc"), pick("text", "#eee")];
}

export async function settingsDialog(settings: Settings, info: AppInfo | null, onChange: (s: Settings) => void): Promise<void> {
  await loadCustomThemes();
  let s = { ...settings };
  const save = () => onChange(s);

  const themeGrid = h("div", { class: "themes" });
  const renderThemes = () => {
    const all = [
      ...BUILTIN_THEMES,
      ...customThemes().map((t) => ({ id: t.id, name: t.name, swatch: swatchOf(t.css), dark: true })),
    ];
    themeGrid.replaceChildren(
      ...all.map((t) => {
        const [bg, panel, accent, text] = t.swatch;
        const card = h(
          "button",
          { class: `theme-card${s.theme === t.id ? " on" : ""}`, type: "button" },
          h(
            "div",
            { class: "preview" },
            h("i", { style: `background:${panel}` }),
            h("div", { class: "pr", style: `background:${bg}` }, h("b", { style: `background:${accent}` }), h("b", { style: `background:${text};opacity:.5` }), h("b", { style: `background:${text};opacity:.25` })),
          ),
          h("div", { class: "name" }, t.name),
        );
        card.addEventListener("click", () => {
          s = { ...s, theme: t.id };
          applyTheme(t.id);
          save();
          renderThemes();
        });
        return card;
      }),
    );
  };
  renderThemes();

  const check = (label: string, key: "openFolderAfterExtract" | "confirmDelete" | "showPreview" | "autoUpdate") => {
    const c = h("input", { type: "checkbox", checked: s[key] });
    c.addEventListener("change", () => {
      s = { ...s, [key]: c.checked };
      save();
    });
    return h("label", { class: "check" }, c, label);
  };
  const ow = segmented<Overwrite>(
    [
      { value: "rename", label: "Keep both" },
      { value: "overwrite", label: "Replace" },
      { value: "skip", label: "Skip" },
    ],
    s.overwrite,
    (v) => {
      s = { ...s, overwrite: v };
      save();
    },
  );

  const recovery = segmented<string>(
    [1, 3, 5, 10, 20].map((n) => ({ value: String(n), label: `${n}%` })),
    String(s.recoveryPercent),
    (v) => {
      s = { ...s, recoveryPercent: Number(v) };
      save();
    },
  );

  // Explorer right-click menu (Windows only).
  const menuStatus = await api.explorerMenuStatus().catch(() => ({ supported: false, installed: false }));
  const menuBox = h("input", { type: "checkbox", checked: menuStatus.installed });
  const menuNote = h("small", { class: "hint" }, "Right-click files and folders in Explorer to compress or extract them. On Windows 11 it's under \"Show more options\".");
  menuBox.addEventListener("change", async () => {
    menuBox.disabled = true;
    try {
      const st = await api.setExplorerMenu(menuBox.checked);
      menuBox.checked = st.installed;
      s = { ...s, explorerMenu: st.installed };
    } catch (e) {
      menuBox.checked = !menuBox.checked;
      menuNote.textContent = `Couldn't change the Explorer menu: ${errorText(e)}`;
    } finally {
      menuBox.disabled = false;
    }
  });
  const menuRow = menuStatus.supported
    ? h("div", { class: "field" }, h("label", { class: "check" }, menuBox, "Add Riddle-RAR to the Explorer right-click menu"), menuNote)
    : null;

  modal(
    "Settings",
    [
      h("div", { class: "field" }, h("span", { class: "label" }, "Theme"), themeGrid),
      h(
        "p",
        { class: "hint" },
        "Make your own theme: copy sample-theme.css in the themes folder, change the colours, and reopen Settings. ",
        info ? button("Open themes folder", "small", () => void openPath(info.themesDir)) : null,
      ),
      h("div", { class: "field" }, h("span", { class: "label" }, "When extracted files already exist"), ow.el),
      check("Open the folder after extracting", "openFolderAfterExtract"),
      check("Ask before deleting files from an archive", "confirmDelete"),
      check("Show the preview pane (F3)", "showPreview"),
      check("Update Riddle-RAR automatically when it starts", "autoUpdate"),
      menuRow,
      h(
        "div",
        { class: "field" },
        h("span", { class: "label" }, "Recovery data size for Protect"),
        recovery.el,
        h("small", { class: "hint" }, "More recovery data can repair bigger damage but takes more disk space. 5% is a good default."),
      ),
      info
        ? h(
            "dl",
            { class: "kv" },
            h("dt", {}, "Engine"),
            h("dd", {}, info.engineVersion ?? "7-Zip not found"),
            h("dt", {}, "Engine path"),
            h("dd", {}, info.enginePath ?? "-"),
            h("dt", {}, "Settings folder"),
            h("dd", {}, info.configDir),
          )
        : null,
    ],
    [],
    () => undefined,
    true,
  );
}

// ------------------------------------------------------------ about

export function aboutDialog(info: AppInfo | null, checkUpdates: () => void): void {
  const link = (label: string, url: string, icon: string, primary = false) => button(label, primary ? "primary" : "", () => void openUrl(url), icon);
  modal(
    "About",
    [
      h(
        "div",
        { class: "about" },
        h("img", { class: "app", src: appIcon, alt: "" }),
        h("h1", {}, "Riddle-RAR"),
        h("div", { class: "hint" }, `Version ${info?.version ?? ""} · free and open source (MIT)`),
        h("p", { class: "hint" }, "Riddle-RAR is free, with no ads. If it saves you time, a coffee on Ko-fi keeps it going."),
        h("div", { class: "links" }, link("Riddle Coding", PORTFOLIO_URL, `<img src="${riddleLogo}" alt="" style="width:18px;height:18px">`, true), link("Support on Ko-fi", DONATE_URL, ui.heart), link("Source on GitHub", REPO_URL, ui.github), button("Check for updates", "", checkUpdates, ui.extract)),
        h(
          "p",
          { class: "credits" },
          "Made by Dan Riddle. Archive engine: 7-Zip by Igor Pavlov (GNU LGPL + unRAR restriction), bundled unchanged. RAR is a format of RARLAB; Riddle-RAR reads RAR archives but does not create them. Riddle-RAR is not affiliated with WinRAR or RARLAB.",
        ),
      ),
    ],
    [],
    () => undefined,
  );
}
