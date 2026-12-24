/// Apps — uninstall an app with everything that is provably its own.
///
/// The list on the right comes from the backend with the evidence for each
/// item, and the backend checks every item again before it goes. What another
/// app shares is shown as kept, never offered.

import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../lib/api";
import { count, fmt, shortPath, timeAgo } from "../lib/format";
import type { AppItem, AppPlan, AppRow, UninstallStep } from "../lib/types";
import { useCleaner } from "./Dialogs";
import { Icon } from "./Icon";
import { AppIcon, Check, Empty, Loading, Notice, PageHead, SearchField, Segments, Spinner, Tag } from "./ui";

type Sort = "size" | "name" | "unused";

const KIND: Record<AppItem["kind"], string> = {
  app: "App", data: "Data", container: "Data", cache: "Cache", settings: "Settings", log: "Logs",
  launch: "Starts by itself", helper: "Helper", record: "macOS record",
};

export function AppsPage() {
  const [apps, setApps] = useState<AppRow[] | null>(null);
  const [error, setError] = useState("");
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<Sort>("size");
  const [chosen, setChosen] = useState<string | null>(null);

  const load = () => api.listApps().then((a) => { setApps(a); setError(""); }).catch((e) => setError(String(e)));
  useEffect(() => { void load(); }, []);

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (apps ?? [])
      .filter((a) => !q || a.name.toLowerCase().includes(q) || a.bundle_id.toLowerCase().includes(q))
      .sort((a, b) => sort === "name" ? a.name.localeCompare(b.name)
        : sort === "size" ? b.size - a.size
        // never opened first, then the longest ago
        : (a.last_opened ?? "").localeCompare(b.last_opened ?? ""));
  }, [apps, query, sort]);

  return (
    <>
      <PageHead title="Apps" sub="Removes an app with everything it left on this Mac. Files another app also uses stay." />
      <div className="toolbar">
        <SearchField value={query} onChange={setQuery} placeholder="Find an app" />
        <Segments label="Sort" value={sort} onChange={setSort} options={[["size", "Largest"], ["unused", "Unused longest"], ["name", "Name"]]} />
        <span className="grow" />
        <span className="dim">{apps && count(shown.length, "app")}</span>
        <button className="tool" title="Read the list again" aria-label="Read the list again" onClick={() => void load()}><Icon name="refresh" size={16} /></button>
      </div>
      {error && <Notice kind="bad" action={<button className="link" onClick={() => void load()}>Try again</button>}>The apps could not be listed: {error}</Notice>}
      {!apps && !error && <Loading>Reading your apps</Loading>}
      {apps && (
        <div className="duo">
          <div className="panel-list">
            {shown.map((a) => (
              <button key={a.path} type="button" className="row" aria-pressed={chosen === a.path} onClick={() => setChosen(a.path)}>
                <AppIcon path={a.path} size={34} />
                <span className="row-main">
                  <span className="row-name">{a.name}</span>
                  <span className="row-note">{a.running ? "Open now" : a.last_opened ? `Used ${timeAgo(a.last_opened).toLowerCase()}` : "No use recorded"}</span>
                </span>
                {a.locked ? <Icon name="lock" size={14} /> : <span className="row-size">{fmt(a.size)}</span>}
              </button>
            ))}
            {shown.length === 0 && <div className="row dim">No app matches “{query}”.</div>}
          </div>
          {chosen
            ? <AppSheet key={chosen} path={chosen} onGone={() => { setChosen(null); void load(); }} />
            : <Empty icon="apps" title="Choose an app">You see every file that belongs to it, and why, before anything goes.</Empty>}
        </div>
      )}
    </>
  );
}

function AppSheet({ path, onGone }: { path: string; onGone: () => void }) {
  const [plan, setPlan] = useState<AppPlan | null>(null);
  const [error, setError] = useState("");
  const [ticked, setTicked] = useState<Set<string>>(new Set());
  const [steps, setSteps] = useState<UninstallStep[]>([]);
  const [stuck, setStuck] = useState(false);
  const alive = useRef(true);

  async function load() {
    setPlan(null); setError("");
    try {
      const p = await api.planUninstall(path);
      if (!alive.current) return;
      setPlan(p);
      setTicked(new Set(p.items.filter((i) => i.ticked).map((i) => i.path)));
    } catch (e) { if (alive.current) setError(String(e)); }
  }
  useEffect(() => {
    alive.current = true;
    void load();
    const off = listen<UninstallStep>("uninstall-step", (e) => {
      setSteps((p) => [...p.filter((s) => s.id !== e.payload.id), e.payload]);
    });
    return () => { alive.current = false; off.then((f) => f()).catch(() => {}); };
  }, []);

  const cleaner = useCleaner((report) => {
    setSteps([]);
    if (report.dry_run) return;
    const gone = report.results.some((r) => r.path === path && ["trashed", "deleted", "missing"].includes(r.status));
    if (gone && report.failed === 0) onGone(); else void load();
  });

  if (error) return <Notice kind="bad" action={<button className="link" onClick={() => void load()}>Try again</button>}>{error}</Notice>;
  if (!plan) return <div className="sheet"><Loading>Finding everything that belongs to this app</Loading></div>;

  const { app } = plan;
  const parts = plan.items.filter((i) => i.kind !== "app");
  const sure = parts.filter((i) => i.proof !== "unsure");
  const unsure = parts.filter((i) => i.proof === "unsure");
  const picked = parts.filter((i) => ticked.has(i.path));
  const total = (plan.app_gone ? 0 : app.size) + picked.reduce((n, i) => n + i.size, 0);
  const hidden = picked.filter((i) => i.hidden).length;
  const admin = (plan.app_needs_admin && !plan.app_gone) || picked.some((i) => i.needs_admin);

  function run(dryRun: boolean, force = false) {
    setSteps([]); setStuck(false);
    const items = [
      ...(plan!.app_gone ? [] : [{ id: path, path, size: app.size, label: app.name }]),
      ...picked.map((i) => ({ id: i.path, path: i.path, size: i.size, caution: i.caution })),
    ];
    cleaner.start(items, dryRun, {
      title: `Uninstall ${app.name}?`,
      confirmLabel: force ? "Force quit and uninstall" : "Uninstall",
      intro: (
        <>
          {app.running && <div>{force ? `${app.name} will be ended at once. Unsaved work in it is lost.` : `${app.name} is open. It will be asked to quit first and may ask you to save.`}</div>}
          <div>{count(items.length, "item")} ({fmt(total)}{hidden > 0 ? " or more" : ""}) will move to the Trash. Put them back from History until the Trash is emptied.</div>
          {admin && <div>macOS will ask for an administrator password, because some parts are installed for all users.</div>}
        </>
      ),
      runner: async (dry) => {
        try { return await api.uninstallApp(path, picked.map((i) => i.path), dry, force); }
        catch (e) { if (String(e).includes("did not close")) setStuck(true); throw e; }
      },
    });
  }

  const row = (i: AppItem) => (
    <li key={i.path} className="row">
      <Check on={ticked.has(i.path)} disabled={cleaner.busy} label={i.path} onChange={(on) => setTicked((p) => {
        const n = new Set(p); if (on) n.add(i.path); else n.delete(i.path); return n;
      })} />
      <div className="row-main">
        <div className="row-name">{KIND[i.kind] ?? i.kind}{i.needs_admin && <Tag title="Needs an administrator password">administrator</Tag>}</div>
        <div className="row-path" title={i.path}>{shortPath(i.path)}</div>
        {i.caution ? <div className="row-why">{i.caution}</div> : <div className="row-note">{i.reason}</div>}
      </div>
      <span className="row-size">{i.hidden ? "size hidden" : fmt(i.size)}</span>
      <button type="button" className="tool" title="Show in Finder" aria-label={`Show ${i.path} in Finder`} onClick={() => { api.openInFinder(i.path).catch(() => {}); }}><Icon name="finder" size={16} /></button>
    </li>
  );

  return (
    <section className="sheet" aria-label={app.name}>
      <div className="sheet-head">
        <AppIcon path={path} size={60} />
        <div>
          <h2>{app.name}</h2>
          <span className="dim">Version {app.version || "unknown"}, {app.source === "Direct" ? "installed directly" : `from ${app.source}`}, {fmt(app.size)}</span>
        </div>
        {app.running && <Tag tone="info">open</Tag>}
      </div>

      {app.locked ? <Notice>{app.locked} It cannot be uninstalled here.</Notice> : (
        <>
          <div className="stack">
            {plan.app_gone && <Notice>The app itself is already gone. This is what it left behind.</Notice>}
            {plan.finder_first && <Notice kind="warn">{plan.finder_first}</Notice>}
            {plan.own_uninstaller && (
              <Notice action={<button className="link" onClick={() => { api.openInFinder(plan.own_uninstaller!).catch(() => {}); }}>Show it</button>}>
                The maker supplies an uninstaller. It may remove deeper parts that need its own steps.
              </Notice>
            )}
            {plan.notes.map((n) => <Notice key={n}>{n}</Notice>)}
            {hidden > 0 && (
              <Notice action={<button className="link" onClick={() => { api.openFullDiskAccessSettings().catch(() => {}); }}>Open settings</button>}>
                macOS hides the size of {count(hidden, "item")} until DevDisk has Full Disk Access.
              </Notice>
            )}
            {stuck && (
              <Notice kind="warn" action={<button className="link" onClick={() => run(false, true)}>Force it to quit…</button>}>
                {app.name} did not close. Look for a question in its window, or force it to quit. Nothing was removed.
              </Notice>
            )}
          </div>

          {sure.length > 0 && <><h3>Belongs to {app.name}</h3><ul className="rows">{sure.map(row)}</ul></>}
          {unsure.length > 0 && <><h3>Probably belongs to it, your decision</h3><ul className="rows">{unsure.map(row)}</ul></>}
          {parts.length === 0 && <p className="dim">It left nothing else on this Mac.</p>}
          {plan.kept.length > 0 && (
            <details>
              <summary>Stays: {count(plan.kept.length, "item")} something else also uses</summary>
              <ul className="rows">
                {plan.kept.map((k) => (
                  <li key={k.path} className="row"><Icon name="lock" size={16} className="dim" />
                    <div className="row-main"><div className="row-path" title={k.path}>{shortPath(k.path)}</div><div className="row-note">{k.reason}</div></div></li>
                ))}
              </ul>
            </details>
          )}

          <div className="sheet-foot">
            {cleaner.busy ? (
              <div className="steps" role="status">
                {steps.length === 0 && <span className="step on"><Spinner />Starting</span>}
                {steps.map((s) => (
                  <span key={s.id} className={`step ${s.state === "running" ? "on" : s.state === "failed" ? "bad" : ""}`}>
                    {s.state === "running" ? <Spinner /> : <Icon name={s.state === "done" ? "check" : "warning"} size={16} />}{s.text}
                  </span>
                ))}
              </div>
            ) : <span className="dim">{fmt(total)}{hidden > 0 ? " or more" : ""} in {count(picked.length + (plan.app_gone ? 0 : 1), "item")}</span>}
            <button className="btn" disabled={cleaner.busy} onClick={() => run(true)}>Preview</button>
            <button className="btn danger" disabled={cleaner.busy || (plan.app_gone && picked.length === 0)} onClick={() => run(false)}>Uninstall…</button>
          </div>
        </>
      )}
      {cleaner.dialogs}
    </section>
  );
}
