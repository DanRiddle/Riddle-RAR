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
}

export interface JobEvent {
  id: number;
  kind: "extract" | "create" | "add" | "delete" | "test";
  title: string;
  state: "running" | "done" | "failed" | "cancelled";
  percent: number;
  current: string | null;
  error: string | null;
  errorKind: string | null;
  output: string | null;
  archive: string | null;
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
  takeStartupFile: () => invoke<string | null>("take_startup_file"),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (value: Settings) => invoke<Settings>("save_settings", { value }),
  forgetRecent: (path: string | null) => invoke<Settings>("forget_recent", { path }),
  customThemes: () => invoke<CustomTheme[]>("custom_themes"),
  openArchive: (path: string, password: string | null) => invoke<Listing>("open_archive", { path, password }),
  pathKind: (path: string) => invoke<{ exists: boolean; isDir: boolean; size: number }>("path_kind", { path }),
  extractTarget: (archive: string, singleRoot: boolean) => invoke<string>("extract_target", { archive, singleRoot }),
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
  }) => invoke<number>("start_create", { req }),
  startAdd: (archive: string, sources: string[], inside: string, password: string | null) =>
    invoke<number>("start_add", { archive, sources, inside, password }),
  startDelete: (archive: string, items: string[], password: string | null) =>
    invoke<number>("start_delete", { archive, items, password }),
  startTest: (archive: string, password: string | null) => invoke<number>("start_test", { archive, password }),
  cancelJob: (id: number) => invoke<void>("cancel_job", { id }),
  extractTemp: (archive: string, items: string[], base: string, password: string | null) =>
    invoke<string[]>("extract_temp", { archive, items, base, password }),
  dragIconPath: () => invoke<string>("drag_icon_path"),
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

/** Extensions Riddle-RAR opens as archives when dropped or launched. */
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
