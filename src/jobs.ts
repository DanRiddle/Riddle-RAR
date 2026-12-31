// Job panel: shows every running or finished background job with progress,
// time left, cancel, and quick actions when done.
import { listen } from "@tauri-apps/api/event";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, type JobEvent } from "./api";
import { ui } from "./icons";
import { formatDuration, formatSize, h } from "./util";

interface Tracked {
  ev: JobEvent;
  started: number;
  el: HTMLElement;
  timer?: number;
  /** Recent (time, bytes) points, for the speed over the last few seconds. */
  points: [number, number][];
}

const SPEED_WINDOW = 5000;

/** Bytes per second over the last few seconds, or 0 when not known yet. */
function speed(t: Tracked): number {
  const now = performance.now();
  if (t.ev.bytes !== null) t.points.push([now, t.ev.bytes]);
  while (t.points.length > 2 && now - t.points[0][0] > SPEED_WINDOW) t.points.shift();
  if (t.points.length < 2) return 0;
  const [t0, b0] = t.points[0];
  const [t1, b1] = t.points[t.points.length - 1];
  return t1 - t0 < 1000 ? 0 : Math.max(0, ((b1 - b0) / (t1 - t0)) * 1000);
}

export class JobPanel {
  private jobs = new Map<number, Tracked>();

  constructor(
    private readonly el: HTMLElement,
    private readonly onFinished: (ev: JobEvent) => void,
    private readonly openArchive: (path: string) => void,
  ) {
    void listen<JobEvent>("job", (e) => this.update(e.payload));
  }

  running(): JobEvent[] {
    return [...this.jobs.values()].map((j) => j.ev).filter((ev) => ev.state === "running");
  }

  runningCount(): number {
    return this.running().length;
  }

  private update(ev: JobEvent): void {
    let t = this.jobs.get(ev.id);
    const wasRunning = t?.ev.state === "running";
    if (!t) {
      t = { ev, started: performance.now(), el: h("div", { class: "job" }), points: [] };
      this.jobs.set(ev.id, t);
      this.el.prepend(t.el);
    }
    t.ev = ev;
    this.render(t);
    if (ev.state !== "running" && (wasRunning || !t.timer)) {
      this.onFinished(ev);
      // A warning stays until it is dismissed.
      if ((ev.state === "done" && !ev.warning) || ev.state === "cancelled") {
        window.clearTimeout(t.timer);
        const id = ev.id;
        t.timer = window.setTimeout(() => this.dismiss(id), ev.state === "done" ? 9000 : 3000);
        t.el.addEventListener("mouseenter", () => window.clearTimeout(this.jobs.get(id)?.timer), { once: true });
      }
    }
  }

  /** Removes a job card, for example a failed attempt that is being retried. */
  dismiss(id: number): void {
    const t = this.jobs.get(id);
    if (!t) return;
    t.el.remove();
    this.jobs.delete(id);
  }

  private render(t: Tracked): void {
    const ev = t.ev;
    const pct = Math.max(0, Math.min(100, ev.percent));
    t.el.className = `job ${ev.state}${ev.warning ? " warned" : ""}`;
    const elapsed = (performance.now() - t.started) / 1000;
    let sub: string;
    switch (ev.state) {
      case "running": {
        const left = pct > 2 && elapsed > 1.5 ? formatDuration((elapsed * (100 - pct)) / pct) : "";
        const rate = speed(t);
        sub = [`${pct.toFixed(0)}%`, rate > 0 && `${formatSize(rate)}/s`, left && `about ${left} left`, ev.current].filter(Boolean).join(" · ");
        break;
      }
      case "done":
        sub = ev.warning
          ? `Finished with a warning: ${ev.warning}`
          : `Finished in ${formatDuration(elapsed) || "under a second"}${ev.output ? ` · ${ev.output}` : ""}`;
        break;
      case "cancelled":
        sub = "Cancelled";
        break;
      default:
        sub = ev.error ?? "Failed";
    }
    const acts = h("div", { class: "acts" });
    const btn = (label: string, fn: () => void, icon?: string, cls = "") => {
      const b = h("button", { class: `btn small ${cls}`, type: "button" });
      if (icon) b.insertAdjacentHTML("beforeend", icon);
      b.append(label);
      b.addEventListener("click", fn);
      acts.append(b);
    };
    if (ev.state === "running") {
      btn("Cancel", () => void api.cancelJob(ev.id), ui.stop);
    } else {
      if (ev.state === "done" && ev.kind === "extract" && ev.output) btn("Open folder", () => void openPath(ev.output!).catch(() => undefined), ui.folderOpen, "primary");
      const openable = ev.kind === "create" || ev.kind === "convert" || ev.kind === "repair";
      if (ev.state === "done" && (ev.kind === "sfx" || ev.kind === "protect") && ev.output) {
        btn("Show in folder", () => void revealItemInDir(ev.output!).catch(() => undefined), ui.folderOpen);
      }
      if (ev.state === "done" && openable && ev.output && !ev.output.toLowerCase().endsWith(".exe")) {
        btn("Open", () => this.openArchive(ev.output!), ui.open, "primary");
        btn("Show in folder", () => void revealItemInDir(ev.output!).catch(() => undefined), ui.folderOpen);
      }
      const x = h("button", { class: "iconbtn", title: "Dismiss", "aria-label": "Dismiss" });
      x.innerHTML = ui.close;
      x.addEventListener("click", () => this.dismiss(ev.id));
      acts.append(x);
    }
    const bar = h("div", { class: "bar" }, h("i", { style: `width:${ev.state === "failed" ? 100 : pct}%` }));
    const title = ev.state === "done" ? doneTitle(ev.title) : ev.title;
    t.el.replaceChildren(h("div", { class: "t" }, h("span", {}, title)), bar, h("div", { class: "sub", title: sub }, sub), acts);
  }
}

const PAST: Record<string, string> = {
  Extracting: "Extracted",
  Creating: "Created",
  Adding: "Added",
  Deleting: "Deleted",
  Testing: "Tested",
  Renaming: "Renamed",
  Repairing: "Repaired",
  Scanning: "Scanned",
  Converting: "Converted",
  Checking: "Checked",
  Calculating: "Calculated",
  Running: "Ran",
  Making: "Made",
};

/** "Extracting x" becomes "Extracted x" once a job finishes. */
function doneTitle(title: string): string {
  const [verb, ...rest] = title.split(" ");
  return PAST[verb] ? [PAST[verb], ...rest].join(" ") : title;
}
