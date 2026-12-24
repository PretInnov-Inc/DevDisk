/// The panel under the menu bar icon: how full the drives are, what could be
/// cleaned, and the way into the app. It never cleans anything itself.

import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../lib/api";
import { fmt, timeAgo } from "../lib/format";
import { loadSettings } from "../lib/settings";
import { needsYou } from "../lib/updates";
import type { BackgroundState, HealthInfo, SystemStats } from "../lib/types";
import { Icon } from "./Icon";
import { Meter, Spinner, Vessel } from "./ui";

export function MenuBarPanel() {
  const [stats, setStats] = useState<SystemStats | null>(null);
  const [health, setHealth] = useState<HealthInfo | null>(null);
  const [state, setState] = useState<BackgroundState | null>(null);
  const [news, setNews] = useState(0);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState("");

  const load = useCallback(() => {
    void loadSettings(true);
    api.getSystemStats().then(setStats).catch(() => {});
    api.getHealth().then(setHealth).catch(() => {});
    api.backgroundState().then(setState).catch(() => {});
    api.updatesState().then((u) => setNews(u.rows.filter(needsYou).length)).catch(() => {});
  }, []);

  useEffect(() => {
    load();
    const off = listen("panel-opened", load);
    // only while someone is looking
    const t = window.setInterval(() => { if (!document.hidden) api.getSystemStats().then(setStats).catch(() => {}); }, 5000);
    return () => { window.clearInterval(t); off.then((f) => f()).catch(() => {}); };
  }, [load]);

  async function check() {
    setChecking(true); setError("");
    try { const last = await api.backgroundCheck(); setState({ last, checking: false }); }
    catch (e) { setError(String(e)); }
    finally { setChecking(false); }
  }

  const go = (page?: string) => { api.showMain(page).catch(() => {}); };
  const busy = checking || !!state?.checking;
  // the drives DevDisk can clean; there is room for four
  const drives = (stats?.volumes ?? []).filter((v) => v.role === "startup" || v.role === "data").slice(0, 4);
  return (
    <div className="mb">
      <div className="mb-drives">
        {drives.map((v) => <Vessel key={v.mount} volume={v} height={104} />)}
        {!stats && <div className="loading"><Spinner size={20} /></div>}
      </div>

      <div className="mb-junk">
        <div>
          <strong>{state?.last ? fmt(state.last.bytes) : "Not checked"}</strong>
          <span>{busy ? "Looking for junk. Nothing is removed." : state?.last ? `safe to clean, checked ${timeAgo(state.last.at * 1000).toLowerCase()}` : "See what could be cleaned."}</span>
        </div>
        <button className="tool" disabled={busy} onClick={check} title="Check for junk" aria-label="Check for junk">{busy ? <Spinner /> : <Icon name="refresh" size={16} />}</button>
      </div>
      {error && <p className="bad-text">{error}</p>}
      <button className="btn primary wide" onClick={() => go("system")}>Review and clean…</button>

      {stats && (
        <div className="mb-meters">
          <div><span>Memory</span><Meter value={stats.memory.used_percent} /><span>{stats.memory.used_percent.toFixed(0)}%</span></div>
          <div><span>Processor</span><Meter value={stats.cpu_usage} /><span>{stats.cpu_usage.toFixed(0)}%</span></div>
        </div>
      )}

      <div className="mb-links">
        <button onClick={() => go("assistant")}><Icon name="chat" />Ask the Assistant</button>
        <button onClick={() => go("apps")}><Icon name="apps" />Uninstall an app</button>
        <button onClick={() => go("updates")}><Icon name="up" />{news > 0 ? `Updates, ${news} for you` : "Updates"}</button>
        <button onClick={() => go("startup")}><Icon name="bolt" />Startup & permissions</button>
      </div>
      <div className="mb-foot">
        <button className="link" onClick={() => go()}>Open DevDisk</button>
        <span className="dim">{health ? `Trash ${fmt(health.trash_size)}` : ""}</span>
        <button className="link" onClick={() => go("settings")}>Settings</button>
      </div>
    </div>
  );
}
