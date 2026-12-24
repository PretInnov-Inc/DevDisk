/// First launch: what DevDisk needs to do everything it can.

import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api } from "../lib/api";
import type { SetupStatus } from "../lib/types";
import { Icon } from "./Icon";
import { Notice, Spinner } from "./ui";

export function SetupScreen({ onDone }: { onDone: () => void }) {
  const [status, setStatus] = useState<SetupStatus | null>(null);
  const [log, setLog] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const box = useRef<HTMLPreElement>(null);

  const check = () => api.checkSetup().then(setStatus).catch((e) => setError(String(e)));
  useEffect(() => {
    const off = listen<string>("install-log", (e) => setLog((p) => [...p, e.payload]));
    void check();
    // the permission is given in another window; notice it on the way back
    window.addEventListener("focus", check);
    return () => { off.then((f) => f()).catch(() => {}); window.removeEventListener("focus", check); };
  }, []);
  useEffect(() => { box.current?.scrollTo(0, box.current.scrollHeight); }, [log]);

  async function installMole() {
    setBusy(true); setLog([]); setError("");
    try { await api.installMole(); } catch (e) { setError(String(e)); }
    setBusy(false); void check();
  }

  const row = (ok: boolean, name: string, why: string, action: ReactNode) => (
    <li className="row" style={{ alignItems: "center" }}>
      <Icon name={ok ? "check" : "info"} className={ok ? "ok" : "dim"} />
      <div className="row-main"><div className="row-name">{name}</div><div className="row-note">{why}</div></div>
      {!ok && action}
    </li>
  );
  return (
    <div className="setup" data-tauri-drag-region>
      <div>
        <h1>{status?.all_ready ? "Everything is ready" : "Let DevDisk see your drives"}</h1>
        <p className="lead">It only looks until you confirm a list. These let it look everywhere.</p>
        {!status && !error && <Spinner size={24} />}
        {status && (
          <ul className="panel-list">
            {row(status.full_disk_access, "Full Disk Access", "Without it macOS hides Mail, Safari and other apps' data. Add DevDisk in the list, then reopen it.",
              <button className="btn primary" onClick={() => { api.openFullDiskAccessSettings().catch((e) => setError(String(e))); }}>Open settings</button>)}
            {row(status.homebrew_installed, "Homebrew", "Installs the tool below.",
              <button className="btn" onClick={() => { openUrl("https://brew.sh").catch((e) => setError(String(e))); }}>Open brew.sh</button>)}
            {row(status.mole_installed, "mole", "A command line tool that finds developer files and reads the live status.",
              <button className="btn" disabled={busy || !status.homebrew_installed} onClick={() => void installMole()}>{busy ? <><Spinner />Installing…</> : "Install"}</button>)}
          </ul>
        )}
        {log.length > 0 && <pre ref={box} className="log">{log.join("\n")}</pre>}
        {error && <Notice kind="bad">{error}</Notice>}
        {status?.all_ready
          ? <button className="btn primary" onClick={onDone}>Open DevDisk</button>
          : <button className="link" onClick={onDone}>Continue without, with fewer results</button>}
      </div>
    </div>
  );
}
