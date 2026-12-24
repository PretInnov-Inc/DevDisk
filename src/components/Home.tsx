/// Home — the drives, what could go, and one place to say what you want.

import { useState } from "react";
import { count, fmt, timeAgo } from "../lib/format";
import { allItems, bytes, HUE, realPath } from "../lib/junk";
import type { JunkItem } from "../lib/junk";
import { ALL_PARTS, useScans } from "../lib/scans";
import type { VolumeInfo } from "../lib/types";
import { useChat } from "./AssistantPage";
import { Icon } from "./Icon";
import type { Page } from "./Sidebar";
import { Meter, PageHead, Spinner, Vessel } from "./ui";
import type { Layer } from "./ui";

/** The drive an item is on: the longest mount point its path starts with. */
function driveOf(i: JunkItem, volumes: VolumeInfo[]): string {
  const path = realPath(i);
  const hits = volumes.filter((v) => v.mount !== "/" && path.startsWith(v.mount + "/"));
  return hits.sort((a, b) => b.mount.length - a.mount.length)[0]?.mount ?? "/";
}

export function Home({ onPage, onPurge, onEmptyTrash }: { onPage: (p: Page) => void; onPurge: () => void; onEmptyTrash: () => void }) {
  const { stats, health, sections, isTicked, running, scan, scannedAt } = useScans();
  const { send } = useChat();
  const [text, setText] = useState("");
  const all = [...sections.system, ...sections.developer];
  const found = allItems(all);
  const ready = found.filter(isTicked);
  const looked = Object.values(scannedAt).filter((t): t is number => !!t);
  const busy = running.size > 0;
  const volumes = stats?.volumes ?? [];

  const layers = (mount: string): Layer[] => {
    const here = all.map((s) => ({ s, items: s.items.filter((i) => driveOf(i, volumes) === mount) }));
    const groups = [...new Set(all.map((s) => s.group))].map((g) => ({
      label: g, color: HUE[g], bytes: bytes(here.filter((x) => x.s.group === g).flatMap((x) => x.items).filter((i) => !isTicked(i))),
    }));
    const loose = bytes(here.flatMap((x) => x.items).filter(isTicked));
    return [...groups, { label: "Ready to clean", color: "var(--sun)", bytes: loose, loose: true }];
  };

  const areas = [
    { page: "system" as Page, label: "System & User", list: sections.system },
    { page: "developer" as Page, label: "Developer", list: sections.developer },
  ];

  return (
    <>
      <PageHead
        title={busy ? "Looking at your drives" : looked.length === 0 ? "What should go?" : ready.length > 0 ? `${fmt(bytes(ready))} can go` : "Nothing needs cleaning"}
        sub={busy ? "You can keep using the app. Nothing is changed." : looked.length === 0 ? "Nothing has been checked yet." : `${count(ready.length, "item")} ticked of ${count(found.length, "item")} found. Checked ${timeAgo(Math.max(...looked)).toLowerCase()}.`}>
        <button className={`btn${looked.length === 0 ? " primary" : ""}`} disabled={busy} onClick={() => void scan(ALL_PARTS)}>
          {busy ? <Spinner /> : <Icon name="refresh" size={16} />}{busy ? "Checking…" : looked.length === 0 ? "Check everything" : "Check again"}
        </button>
        {!busy && ready.length > 0 && <button className="btn primary" onClick={() => { send("Check everything"); onPage("assistant"); }}>Review and clean…</button>}
      </PageHead>

      <form className="ask" onSubmit={(e) => { e.preventDefault(); if (text.trim()) { send(text); onPage("assistant"); } }}>
        <Icon name="chat" size={20} />
        <input value={text} maxLength={500} onChange={(e) => setText(e.target.value)} aria-label="Tell DevDisk what to do"
          placeholder="Say it in your words, like “free up 20 GB but leave Docker alone”" />
        <button className="btn primary" disabled={!text.trim()}>Ask</button>
      </form>

      <div className="home">
        <section className="shelf" aria-label="Your drives">
          {volumes.map((v) => <Vessel key={v.mount} volume={v} layers={layers(v.mount)} height={300} />)}
          {!stats && <div className="loading"><Spinner size={22} /><span>Measuring your drives</span></div>}
        </section>

        <section className="found">
          <h2>What was found</h2>
          {found.length === 0 && <p className="dim">{busy ? "Results appear here as they come in." : "Check your drives to see caches, logs, build folders and leftovers here."}</p>}
          {areas.filter((a) => a.list.length > 0).map((a) => (
            <div key={a.page} className="found-area">
              <button className="found-head" onClick={() => onPage(a.page)}>
                <span>{a.label}</span><span>{fmt(bytes(allItems(a.list)))}</span><Icon name="chevron" size={15} />
              </button>
              {[...a.list].sort((x, y) => bytes(y.items) - bytes(x.items)).slice(0, 4).map((s) => (
                <div key={s.id} className="found-row">
                  <i style={{ background: HUE[s.group] }} /><span>{s.label}</span><span>{fmt(bytes(s.items))}</span>
                </div>
              ))}
            </div>
          ))}
          {ready.length > 0 && <div className="found-key"><i className="loose" />Ready to clean, ticked for you</div>}
        </section>
      </div>

      <section className="gauges" aria-label="This Mac">
        {stats && (
          <>
            <div className="gauge">
              <span>Memory</span><strong>{stats.memory.used_percent.toFixed(0)}%</strong><Meter value={stats.memory.used_percent} />
              <button className="link" onClick={onPurge}>Free the memory cache…</button>
            </div>
            <div className="gauge">
              <span>Processor</span><strong>{stats.cpu_usage.toFixed(0)}%</strong><Meter value={stats.cpu_usage} />
              <button className="link" onClick={() => onPage("status")}>See what is running</button>
            </div>
          </>
        )}
        {health && (
          <>
            <div className="gauge">
              <span>Trash</span><strong>{fmt(health.trash_size)}</strong><div className="gauge-gap" />
              {health.trash_size > 0 ? <button className="link" onClick={onEmptyTrash}>Empty the Trash…</button> : <span className="dim">Empty</span>}
            </div>
            <div className="gauge">
              <span>Health</span><strong>{health.health_score}</strong><Meter value={health.health_score} tone={health.health_score < 60 ? "var(--red)" : "var(--mint)"} />
              <span className="dim">{health.health_msg || "All good"}</span>
            </div>
          </>
        )}
      </section>
    </>
  );
}
