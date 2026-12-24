/// Live progress for a running scan, with a Cancel button.
///
/// The backend emits `scan-progress` events a few times a second (see
/// src-tauri/src/scan_ctl.rs). Cancelling makes the scan command reject with
/// "Scan cancelled" — callers test for that with `isCancelled` and return to
/// their idle view instead of showing an error.

import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../lib/api";
import type { ScanKind, ScanProgressEvent } from "../lib/types";
import { shortPath } from "../lib/format";
import { Spinner } from "./ui";

/** True if a rejected scan command was stopped by the user, not by a fault. */
export function isCancelled(e: unknown): boolean {
  return String(e).includes("Scan cancelled");
}

function elapsedLabel(ms: number): string {
  const s = Math.floor(ms / 1000);
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
}

// ── Shared progress store ────────────────────────────────────────────────────
// One listener for the whole app, alive from startup. A page that is left and
// reopened mid-scan picks up the current step and the real elapsed time
// instead of starting again from "Starting · 0s".

interface Live { progress: ScanProgressEvent; startedAt: number }
const latest = new Map<ScanKind, Live>();
const subscribers = new Set<() => void>();

listen<ScanProgressEvent>("scan-progress", (ev) => {
  const p = ev.payload;
  const prev = latest.get(p.kind);
  // the backend announces every new scan with a "Starting" event at 0 items
  const fresh = !prev || (p.phase === "Starting" && p.items === 0);
  latest.set(p.kind, { progress: p, startedAt: fresh ? Date.now() : prev.startedAt });
  subscribers.forEach((fn) => fn());
}).catch(() => { /* not running inside the app shell (tests, plain browser) */ });

export function ScanProgress({ kind, title, hint }: { kind: ScanKind; title: string; hint?: ReactNode }) {
  const [, rerender] = useState(0);
  const [cancelling, setCancelling] = useState(false);
  const [mountedAt] = useState(() => Date.now());

  useEffect(() => {
    const bump = () => rerender((n) => n + 1);
    subscribers.add(bump);
    const timer = window.setInterval(bump, 1000);
    return () => { subscribers.delete(bump); window.clearInterval(timer); };
  }, [kind]);

  const live = latest.get(kind);
  const progress = live?.progress ?? null;
  const took = elapsedLabel(Math.max(Date.now() - (live?.startedAt ?? mountedAt), 0));

  async function cancel() {
    setCancelling(true);
    try { await api.cancelScan(kind); } catch { /* the scan's own rejection reports the outcome */ }
  }
  return (
    <div className="progress">
      <Spinner size={30} />
      <div>
        <h2>{cancelling ? "Stopping" : title}</h2>
        {hint && <p>{hint}</p>}
        <p role="status">{progress?.phase || "Starting"}{progress && progress.items > 0 ? `, ${progress.items.toLocaleString()} items` : ""}, {took}</p>
        <div className="row-path" title={progress?.current || ""}>{progress?.current ? shortPath(progress.current) : ""}</div>
      </div>
      <button className="btn" onClick={() => void cancel()} disabled={cancelling}>Stop</button>
    </div>
  );
}
