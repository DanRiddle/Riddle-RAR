// Automatic updates: on start, look for a newer release on GitHub, download
// it in the background, and install it. Updates are signed; the updater
// refuses any file that doesn't match the public key in tauri.conf.json.
import { relaunch } from "@tauri-apps/plugin-process";
import { check } from "@tauri-apps/plugin-updater";
import { errorText } from "./api";

export interface UpdateHooks {
  /** True while the user is in the middle of something (an open archive or a running job). */
  busy(): boolean;
  /** Tell the user an update is downloaded, with a button that installs it. */
  offer(version: string, install: () => void): void;
  notify(message: string, kind: "ok" | "error" | "info"): void;
  /** A portable copy can't install itself; it only points to the download. */
  portable(): boolean;
  offerDownload(version: string): void;
}

let running = false;

/**
 * Checks for, downloads and installs an update. When `manual` is false (the
 * check on start) it stays silent unless an update is found. Installing
 * closes the app, runs the installer in passive mode and starts the new version.
 */
export async function updateApp(hooks: UpdateHooks, manual = false): Promise<void> {
  if (running) return;
  running = true;
  try {
    const update = await check();
    if (!update) {
      if (manual) hooks.notify("Riddle RAR is up to date.", "ok");
      return;
    }
    if (hooks.portable()) {
      hooks.offerDownload(update.version);
      return;
    }
    if (manual) hooks.notify(`Downloading Riddle RAR ${update.version}…`, "info");
    await update.download();
    const install = async () => {
      hooks.notify(`Installing Riddle RAR ${update.version}. It will restart in a moment.`, "info");
      try {
        await update.install();
        await relaunch();
      } catch (e) {
        hooks.notify(`The update couldn't be installed: ${errorText(e)}`, "error");
      }
    };
    if (hooks.busy()) hooks.offer(update.version, () => void install());
    else await install();
  } catch (e) {
    // Offline, or GitHub unreachable: try again next start.
    if (manual) hooks.notify(`Couldn't update Riddle RAR: ${errorText(e)}`, "error");
  } finally {
    running = false;
  }
}
