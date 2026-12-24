/// Repairs — small fixes for macOS, and mole's full maintenance run.

import { useState } from "react";
import { api } from "../lib/api";
import { SimpleConfirm } from "./Dialogs";
import { Icon } from "./Icon";
import type { IconName } from "./Icon";
import { Notice, PageHead, Spinner } from "./ui";

interface Task { id: string; icon: IconName; label: string; desc: string; ask?: string }

const TASKS: Task[] = [
  { id: "quicklook", icon: "eye", label: "Reset Quick Look previews", desc: "Fixes wrong or missing file thumbnails in Finder." },
  { id: "launchservices", icon: "apps", label: "Rebuild the “Open With” menu", desc: "Removes duplicate entries and apps that are gone.", ask: "This can take a minute, and icons may look generic for a moment." },
  { id: "dock", icon: "mac", label: "Restart the Dock", desc: "Fixes a frozen Dock. Your apps stay open.", ask: "The Dock disappears for a second. Your apps stay open." },
  { id: "finder", icon: "folder", label: "Restart Finder", desc: "Reloads Finder and its windows.", ask: "Finder windows close and reopen. Copies in progress are interrupted." },
  { id: "dns", icon: "globe", label: "Clear the DNS cache", desc: "Helps when a site or VPN address is out of date. Needs an administrator password." },
  { id: "purge", icon: "brain", label: "Free the memory cache", desc: "macOS does this by itself when needed. Needs an administrator password." },
];

type State = { running?: boolean; done?: string; error?: string };

export function RepairsPage() {
  const [state, setState] = useState<Record<string, State>>({});
  const [asking, setAsking] = useState<Task | null>(null);
  const [full, setFull] = useState<{ phase: "idle" | "looking" | "seen" | "running" | "done" | "error"; text: string }>({ phase: "idle", text: "" });
  const [askFull, setAskFull] = useState(false);

  async function run(id: string) {
    setState((p) => ({ ...p, [id]: { running: true } }));
    try { const done = await api.runMaintenance(id); setState((p) => ({ ...p, [id]: { done } })); }
    catch (e) { setState((p) => ({ ...p, [id]: { error: String(e) } })); }
  }
  async function mole(live: boolean) {
    setAskFull(false);
    setFull({ phase: live ? "running" : "looking", text: "" });
    try { setFull({ text: (await (live ? api.optimizeRun() : api.optimizePreview())).trim(), phase: live ? "done" : "seen" }); }
    catch (e) { setFull({ text: String(e), phase: "error" }); }
  }
  const busy = full.phase === "looking" || full.phase === "running";

  return (
    <>
      <PageHead title="Repairs" sub="For when something on this Mac is stuck or shows old information. None of these frees much space." />
      <ul className="panel-list" style={{ marginBottom: 30 }}>
        {TASKS.map((t) => {
          const s = state[t.id] ?? {};
          return (
            <li key={t.id} className="row" style={{ alignItems: "center" }}>
              <Icon name={t.icon} className="dim" />
              <div className="row-main"><div className="row-name">{t.label}</div><div className="row-note">{t.desc}</div>
                {s.done && <div className="row-note" role="status">{s.done}</div>}{s.error && <div className="bad-text" role="alert">{s.error}</div>}</div>
              <button className="btn" disabled={s.running} onClick={() => (t.ask ? setAsking(t) : void run(t.id))}>{s.running ? <><Spinner />Running…</> : t.ask ? "Run…" : "Run"}</button>
            </li>
          );
        })}
      </ul>

      <h2 className="set-title">Full maintenance</h2>
      <p className="dim" style={{ margin: "-6px 0 14px", maxWidth: "70ch" }}>mole checks DNS and Spotlight, refreshes Finder's caches, clears old app states and repairs broken settings files.</p>
      <div className="toolbar">
        <button className="btn" disabled={busy} onClick={() => void mole(false)}>{full.phase === "looking" ? <><Spinner />Looking…</> : "Preview"}</button>
        <button className="btn primary" disabled={busy} onClick={() => setAskFull(true)}>{full.phase === "running" ? <><Spinner />Running…</> : "Run maintenance…"}</button>
      </div>
      {full.phase === "error" ? <Notice kind="bad">{full.text}</Notice> : full.text && <pre className="log" style={{ maxHeight: 420 }}>{full.text}</pre>}

      {askFull && (
        <SimpleConfirm title="Run the full maintenance?" confirmLabel="Run maintenance" danger={false} onCancel={() => setAskFull(false)} onConfirm={() => void mole(true)}>
          This runs the tasks for real. Preview shows what it plans to do. macOS may ask for an administrator password; without it those tasks are skipped.
        </SimpleConfirm>
      )}
      {asking && (
        <SimpleConfirm title={`${asking.label}?`} confirmLabel="Run" danger={false} onCancel={() => setAsking(null)}
          onConfirm={() => { const { id } = asking; setAsking(null); void run(id); }}>{asking.ask}</SimpleConfirm>
      )}
    </>
  );
}
