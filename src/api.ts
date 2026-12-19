// Typed wrappers around the Rust commands in src-tauri/src/lib.rs.
import { invoke } from "@tauri-apps/api/core";

export type Overwrite = "overwrite" | "skip" | "rename";
export type Level = "store" | "fast" | "balanced" | "smallest";
export type CreateFormat = "7z" | "zip" | "tar" | "tar-gz" | "tar-xz" | "tar-bz2" | "tar-zst";

export interface Entry {
  path: string;
  isDir: boolean;
  size: number;
  packed: number | null;
  modified: string | null;
  encrypted: boolean;
  crc: string | null;
  method: string | null;
}

export interface Listing {
  path: string;
  format: string;
  method: string | null;
  solid: boolean;
  physicalSize: number;
  canModify: boolean;
  /** Archive comment (ZIP and RAR), if any. */
  comment: string | null;
  /** A Riddle RAR recovery file (.rrec) sits next to the archive. */
  hasRecovery: boolean;
  /** Problems found while reading, such as an incomplete download. */
  problems: string[];
  entries: Entry[];
}

export interface Settings {
  theme: string;
  recent: string[];
  overwrite: Overwrite;
  createFormat: CreateFormat;
  createLevel: Level;
  openFolderAfterExtract: boolean;
  confirmDelete: boolean;
  showRatio: boolean;
  /** null until the first run decides; then whether the Explorer menu is wanted. */
  explorerMenu: boolean | null;
  showPreview: boolean;
  recoveryPercent: number;
  autoUpdate: boolean;
  /** Try saved passwords before asking when an archive is locked. */
  trySavedPasswords: boolean;
  profiles: Profile[];
}

/** A named set of Create dialog choices. */
export interface Profile {
  name: string;
  format: CreateFormat;
  level: Level;
  encryptNames: boolean;
  volumeSize: number | null;
  sfx: boolean;
  /** Open the password box when this profile is picked. */
  askPassword: boolean;
}

export interface SavedPassword {
  label: string;
  password: string;
}

export interface BatchItem {
  archive: string;
  ok: boolean;
  output: string | null;
  error: string | null;
  /** It worked, but the archive is incomplete or damaged. */
  warning: string | null;
  usedSavedPassword: boolean;
}

export interface BatchReport {
  items: BatchItem[];
  ok: number;
  failed: number;
}

/** What Riddle RAR was started to do, from a double-click or the Explorer menu. */
export interface ShellRequest {
  action: "open" | "add" | "zip" | "7z" | "extract-here" | "extract-to" | "extract" | "scan";
  paths: string[];
}

export interface ExplorerMenu {
  supported: boolean;
  installed: boolean;
}

export interface Health {
  hasRecord: boolean;
  damagedBlocks: number;
  totalBlocks: number;
  repairable: boolean;
  sizeChanged: boolean;
}

export interface ScanReport {
  clean: boolean;
  threats: string[];
  scanner: string;
}

export interface Checksums {
  path: string;
  size: number;
  crc32: string;
  sha256: string;
}

export interface Benchmark {
  ratingMips: number | null;
  compressMips: number | null;
  decompressMips: number | null;
  threads: number | null;
  cpu: string | null;
  raw: string;
}

export interface PreviewData {
  kind: "image" | "text" | "none";
  dataUrl: string | null;
  text: string | null;
  truncated: boolean;
  note: string | null;
}

export interface CustomTheme {
  id: string;
  name: string;
  css: string;
}

export interface AppInfo {
  version: string;
  enginePath: string | null;
  engineVersion: string | null;
  configDir: string;
  themesDir: string;
  platform: string;
  /** Running from a portable folder (portable.txt next to the exe). */
  portable: boolean;
}

export interface JobEvent {
  id: number;
  kind:
    | "extract" | "create" | "add" | "delete" | "test" | "rename" | "protect" | "verify"
    | "repair" | "scan" | "convert" | "sfx" | "checksum" | "benchmark" | "batch-extract" | "batch-test";
  title: string;
  state: "running" | "done" | "failed" | "cancelled";
  percent: number;
  /** Bytes handled so far, when known. */
  bytes: number | null;
  current: string | null;
  error: string | null;
  errorKind: string | null;
  output: string | null;
  archive: string | null;
  /** Report from scan, verify, checksum, benchmark and batch jobs. */
  result: unknown;
  /** The job worked, but the archive is incomplete or damaged. */
  warning: string | null;
}

export interface CmdError {
  kind: "passwordRequired" | "wrongPassword" | "cancelled" | "unsupported" | "engineMissing" | "failed" | "io";
  message: string;
}

export function isCmdError(e: unknown): e is CmdError {
  return typeof e === "object" && e !== null && "kind" in e && "message" in e;
}

export function errorText(e: unknown): string {
  if (isCmdError(e)) return e.message;
  if (e instanceof Error) return e.message;
  return String(e);
}

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  takeStartupRequest: () => invoke<ShellRequest | null>("take_startup_request"),
  explorerMenuStatus: () => invoke<ExplorerMenu>("explorer_menu_status"),
  setExplorerMenu: (enabled: boolean) => invoke<ExplorerMenu>("set_explorer_menu", { enabled }),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (value: Settings) => invoke<Settings>("save_settings", { value }),
  forgetRecent: (path: string | null) => invoke<Settings>("forget_recent", { path }),
  customThemes: () => invoke<CustomTheme[]>("custom_themes"),
  defaultProfiles: () => invoke<Profile[]>("default_profiles"),
  getSavedPasswords: () => invoke<SavedPassword[]>("get_saved_passwords"),
  setSavedPasswords: (list: SavedPassword[]) => invoke<SavedPassword[]>("set_saved_passwords", { list }),
  rememberPassword: (password: string, label: string | null = null) => invoke<void>("remember_password", { password, label }),
  /** A saved password that opens the archive, or null. */
  findSavedPassword: (archive: string) => invoke<string | null>("find_saved_password", { archive }),
  /** `dest` null extracts each archive next to itself. */
  startBatchExtract: (archives: string[], dest: string | null, overwrite: Overwrite) =>
    invoke<number>("start_batch_extract", { archives, dest, overwrite }),
  startBatchTest: (archives: string[]) => invoke<number>("start_batch_test", { archives }),
  openArchive: (path: string, password: string | null) => invoke<Listing>("open_archive", { path, password }),
  pathKind: (path: string) => invoke<{ exists: boolean; isDir: boolean; size: number }>("path_kind", { path }),
  extractTarget: (archive: string, singleRoot: boolean) => invoke<string>("extract_target", { archive, singleRoot }),
  spaceInfo: (sources: string[], dest: string, store: boolean) =>
    invoke<{ sourceBytes: number; leastBytes: number; destFree: number | null; sameDrive: boolean }>("space_info", {
      sources,
      dest,
      store,
    }),
  suggestArchivePath: (sources: string[], extension: string) =>
    invoke<string>("suggest_archive_path", { sources, extension }),
  startExtract: (req: {
    archive: string;
    dest: string;
    items: string[];
    base: string;
    password: string | null;
    overwrite: Overwrite;
  }) => invoke<number>("start_extract", { req }),
  startCreate: (req: {
    dest: string;
    sources: string[];
    format: CreateFormat;
    level: Level;
    password: string | null;
    encryptNames: boolean;
    volumeSize: number | null;
    sfx?: boolean;
  }) => invoke<number>("start_create", { req }),
  startRename: (archive: string, from: string, newName: string, password: string | null) =>
    invoke<number>("start_rename", { archive, from, newName, password }),
  startProtect: (archive: string, percent: number) => invoke<number>("start_protect", { archive, percent }),
  startCheckRecovery: (archive: string) => invoke<number>("start_check_recovery", { archive }),
  startRepair: (archive: string) => invoke<number>("start_repair", { archive }),
  startScan: (path: string) => invoke<number>("start_scan", { path }),
  startConvert: (archive: string, format: CreateFormat, level: Level, password: string | null, newPassword: string | null) =>
    invoke<number>("start_convert", { archive, format, level, password, newPassword }),
  startMakeSfx: (archive: string) => invoke<number>("start_make_sfx", { archive }),
  startChecksum: (path: string) => invoke<number>("start_checksum", { path }),
  startBenchmark: () => invoke<number>("start_benchmark"),
  sfxAvailable: () => invoke<boolean>("sfx_available"),
  previewFile: (archive: string, entry: string, size: number, password: string | null) =>
    invoke<PreviewData>("preview_file", { archive, entry, size, password }),
  startAdd: (archive: string, sources: string[], inside: string, password: string | null) =>
    invoke<number>("start_add", { archive, sources, inside, password }),
  startDelete: (archive: string, items: string[], password: string | null) =>
    invoke<number>("start_delete", { archive, items, password }),
  startTest: (archive: string, password: string | null) => invoke<number>("start_test", { archive, password }),
  cancelJob: (id: number) => invoke<void>("cancel_job", { id }),
  extractTemp: (archive: string, items: string[], base: string, password: string | null) =>
    invoke<string[]>("extract_temp", { archive, items, base, password }),
  dragIconPath: () => invoke<string>("drag_icon_path"),
  /** Reports `temp-file-changed` when a file opened from an archive is saved. */
  watchTempFile: (path: string) => invoke<void>("watch_temp_file", { path }),
};

export const FORMAT_EXT: Record<CreateFormat, string> = {
  "7z": "7z",
  zip: "zip",
  tar: "tar",
  "tar-gz": "tar.gz",
  "tar-xz": "tar.xz",
  "tar-bz2": "tar.bz2",
  "tar-zst": "tar.zst",
};

/** Extensions Riddle RAR opens as archives when dropped or launched. */
export const ARCHIVE_EXTS = [
  "7z", "zip", "rar", "tar", "gz", "tgz", "xz", "txz", "bz2", "tbz2", "tbz", "zst", "tzst", "zstd",
  "iso", "cab", "wim", "arj", "lzh", "lha", "lzma", "z", "cpio", "rpm", "deb", "dmg", "vhd", "vhdx",
  "squashfs", "001", "jar", "apk", "xpi", "msi",
];

export function looksLikeArchive(path: string): boolean {
  const name = path.toLowerCase();
  const ext = name.slice(name.lastIndexOf(".") + 1);
  return ARCHIVE_EXTS.includes(ext);
}
