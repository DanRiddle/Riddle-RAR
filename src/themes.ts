// Theme handling: built-in themes live in themes/builtin.css, custom themes are
// .css files in the user's themes folder and are injected at runtime.
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type CustomTheme } from "./api";

export interface ThemeInfo {
  id: string;
  name: string;
  /** Colours for the preview card: background, panel, accent, text. */
  swatch: [string, string, string, string];
  dark: boolean;
}

export const BUILTIN_THEMES: ThemeInfo[] = [
  { id: "system", name: "Follow Windows", swatch: ["#121418", "#f6f7f9", "#5b9dff", "#8f96a3"], dark: true },
  { id: "dark", name: "Dark", swatch: ["#121418", "#1a1d23", "#5b9dff", "#e7e9ee"], dark: true },
  { id: "light", name: "Light", swatch: ["#f6f7f9", "#ffffff", "#2563eb", "#1b1f27"], dark: false },
  { id: "riddle-gold", name: "Riddle Gold", swatch: ["#15171b", "#1d2025", "#d4a73c", "#ece7dc"], dark: true },
  { id: "midnight", name: "Midnight Blue", swatch: ["#0b1020", "#111832", "#7c8cff", "#dde5ff"], dark: true },
];

let custom: CustomTheme[] = [];
let current = "dark";
const media = window.matchMedia("(prefers-color-scheme: dark)");

export async function loadCustomThemes(): Promise<CustomTheme[]> {
  try {
    custom = await api.customThemes();
  } catch {
    custom = [];
  }
  let style = document.getElementById("custom-themes") as HTMLStyleElement | null;
  if (!style) {
    style = document.createElement("style");
    style.id = "custom-themes";
    document.head.append(style);
  }
  style.textContent = custom.map((t) => t.css).join("\n");
  return custom;
}

export function customThemes(): CustomTheme[] {
  return custom;
}

function resolve(id: string): string {
  if (id === "system") return media.matches ? "dark" : "light";
  return id;
}

export function applyTheme(id: string): void {
  current = id;
  const resolved = resolve(id);
  document.documentElement.dataset.theme = resolved;
  // Match the native title bar to the theme (light or dark) on Windows.
  const scheme = getComputedStyle(document.documentElement).colorScheme;
  const dark = scheme ? scheme.includes("dark") : resolved !== "light";
  getCurrentWindow()
    .setTheme(dark ? "dark" : "light")
    .catch(() => undefined);
}

media.addEventListener("change", () => {
  if (current === "system") applyTheme("system");
});

export function currentTheme(): string {
  return current;
}
