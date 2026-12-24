/// Updates — what is new, what DevDisk installs by itself, and what is left
/// to the user. Every row says why it is where it is.

import { useCallback, useEffect, useState } from "react";
import type { ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../lib/api";
import { count, timeAgo } from "../lib/format";
import { loadSettings, saveSettings } from "../lib/settings";
import type { Settings, UpdateRow, UpdatesState, UpdateTouched } from "../lib/types";
import { AUTO_OPTIONS, AUTO_TEXT, SOURCE, isPart } from "../lib/updates";
import { Modal } from "./Dialogs";
import { Icon } from "./Icon";
import { AppIcon, Empty, Loading, Notice, PageHead, Segments, Spinner, Tag } from "./ui";

type Step = { state: "running" | "done" | "failed"; text: string };
type Asking = { rows: UpdateRow[]; careful: boolean };

export function UpdatesPage() {
  const [list, setList] = useState<UpdatesState | null>(null);
  const [cfg, setCfg] = useState<Settings | null>(null);
  const [error, setError] = useState("");
  const [steps, setSteps] = useState<Record<string, Step>>({});
  const [asking, setAsking] = useState<Asking | null>(null);
  const [parts, setParts] = useState(false);

  const load = useCallback(() => {
    api.updatesState().then(setList).catch((e) => setError(String(e)));
    loadSettings(true).then(setCfg);
  }, []);
  useEffect(() => {
    load();
    const off = [
      listen("updates-changed", load),
      listen<Step & { id: string }>("update-step", (e) => {
        const { id, ...step } = e.payload;
        setSteps((p) => ({ ...p, [id]: step }));
        if (step.state === "running") setList((p) => p && { ...p, busy: "installing" });
      }),
    ];
    return () => off.forEach((o) => o.then((f) => f()).catch(() => {}));
  }, [load]);

  async function check() {
    setError(""); setSteps({});
    setList((p) => p && { ...p, busy: "checking" });
    try { setList(await api.checkUpdates()); } catch (e) { setError(String(e)); load(); }
  }
  async function install({ rows, careful }: Asking) {
    setAsking(null); setError(""); setSteps({});
    setList((p) => p && { ...p, busy: "installing" });
    try { await api.installUpdates(rows.map((r) => r.id), careful); } catch (e) { setError(String(e)); }
    load();
  }
  async function change(patch: Partial<Settings>) {
    try { await saveSettings({ ...(await loadSettings(true)), ...patch }); } catch (e) { setError(String(e)); }
    load();
  }
  const setRule = (id: string, rule: string) => {
    const rules = { ...(cfg?.update_rules ?? {}) };
    if (rule === "always" || rule === "never") rules[id] = rule; else delete rules[id];
    void change({ update_rules: rules });
  };

  if (!list || !cfg) return error ? <Notice kind="bad">{error}</Notice> : <Loading>Reading the last check</Loading>;
  const busy = list.busy !== "";
  const of = (...s: UpdateRow["state"][]) => list.rows.filter((r) => s.includes(r.state));
  const auto = of("auto", "waits");
  const ready = of("auto");
  const yours = of("you").filter((r) => !isPart(r));
  const along = list.rows.filter(isPart);
  const show = (r: UpdateRow) => (
    <Row key={r.id} r={r} step={steps[r.id]} rule={cfg.update_rules[r.id] ?? ""} busy={busy} onRule={(v) => setRule(r.id, v)}
      onInstall={() => setAsking({ rows: [r], careful: false })} onOpen={() => { api.openUpdate(r.id).catch((e) => setError(String(e))); }} />
  );
  return (
    <>
      <PageHead title="Updates" sub={list.busy === "checking" ? "Asking every source. This takes up to a minute." : list.busy === "installing" ? "Installing, one after the other."
        : list.checked ? `Checked ${timeAgo(list.checked * 1000).toLowerCase()}. ${list.rows.length > 0 ? count(list.rows.length, "update") : "Nothing new"}.` : "Homebrew, the App Store, npm, macOS and your other apps, in one list."}>
        <button className={`btn${list.checked ? "" : " primary"}`} disabled={busy} onClick={() => void check()}>{busy ? <Spinner /> : <Icon name="refresh" size={16} />}{list.checked ? "Check again" : "Check for updates"}</button>
        {ready.length > 0 && <button className="btn primary" disabled={busy} onClick={() => setAsking({ rows: ready, careful: true })}>Install {ready.length} now…</button>}
      </PageHead>
      {error && <Notice kind="bad">{error}</Notice>}
      {list.notes.map((n) => <Notice key={n} kind="warn">{n}</Notice>)}

      <div className="set" style={{ marginBottom: 26 }}>
        <div className="set-row">
          <div><strong>Install without asking</strong><span>{AUTO_TEXT[cfg.auto_update]}{cfg.auto_update !== "off" && cfg.update_check === "off" && " Checking by itself is off in Settings, so nothing is installed until you switch it on."}</span></div>
          <Segments label="Install without asking" value={cfg.auto_update} onChange={(v) => void change({ auto_update: v })} options={AUTO_OPTIONS} />
        </div>
      </div>

      {list.checked > 0 && list.rows.length === 0 && !busy && <Empty icon="check" title="Everything is up to date" />}
      <Group title="Installed by themselves" desc={`At the next ${cfg.update_check === "weekly" ? "weekly" : "daily"} check, while the Mac is on power.`}>{auto.map(show)}</Group>
      <Group title="Your decision" desc="These can change how something works.">{yours.map(show)}</Group>
      <Group title="Updated somewhere else" desc="DevDisk sees the new version but cannot install it.">{of("elsewhere").map(show)}</Group>
      <Group title="Left alone" desc="You chose never.">{of("never").map(show)}</Group>
      {along.length > 0 && (
        <section className="group">
          <div className="folds"><div className="fold">
            <div className="fold-head"><button type="button" aria-expanded={parts} onClick={() => setParts(!parts)}>
              <div className="fold-text"><strong>{count(along.length, "part")} of other programs</strong><span>They come along when a program needs them. Nothing to do.</span></div>
              <Icon name="chevron" size={15} className="turn" />
            </button></div>
            {parts && <ul className="rows">{along.map(show)}</ul>}
          </div></div>
        </section>
      )}
      <Group title="Done lately">
        {list.done.slice(0, 12).map((d) => (
          <li key={`${d.at}${d.title}`} className="row">
            <Icon name={d.ok ? "check" : "warning"} className={d.ok ? "ok" : "bad-text"} />
            <div className="row-main"><div className="row-name">{d.title}<span className="dim">{d.from} to {d.to}</span>{d.by_itself && <Tag>by itself</Tag>}</div>
              {!d.ok && <div className="row-why">{d.message}</div>}</div>
            <span className="row-date">{timeAgo(d.at * 1000)}</span>
          </li>
        ))}
      </Group>

      {asking && <Ask asking={asking} onCancel={() => setAsking(null)} onInstall={() => void install(asking)} />}
    </>
  );
}

function Group({ title, desc, children }: { title: string; desc?: string; children: ReactNode[] }) {
  if (children.length === 0) return null;
  return (
    <section className="group">
      <h2>{title}</h2>{desc && <p className="dim" style={{ margin: "-6px 0 9px" }}>{desc}</p>}
      <ul className="panel-list">{children}</ul>
    </section>
  );
}

function Row({ r, step, rule, busy, onRule, onInstall, onOpen }: {
  r: UpdateRow; step?: Step; rule: string; busy: boolean; onRule: (v: string) => void; onInstall: () => void; onOpen: () => void;
}) {
  const here = r.state !== "elsewhere";
  return (
    <li className="row" style={{ alignItems: "center" }}>
      {r.app ? <AppIcon path={r.app} size={30} /> : <span className="app-icon blank" style={{ width: 30, height: 30 }}><Icon name={r.source === "macos" ? "mac" : "code"} size={16} /></span>}
      <div className="row-main">
        <div className="row-name">{r.title}<Tag>{SOURCE[r.source]}</Tag>{r.state === "waits" && <Tag tone="warn">waiting</Tag>}{r.jump === "big" && r.from && <Tag tone="warn">big step</Tag>}</div>
        <div className="row-note">{r.from ? `${r.from} to ${r.to}` : r.to}</div>
        {step?.state === "failed" ? <div className="row-why">{step.text}</div> : <div className="row-note">{r.why}</div>}
      </div>
      {step?.state === "running" && <Spinner />}
      {here && (
        <select className="field rule" aria-label={`When to update ${r.title}`} value={rule} disabled={busy} onChange={(e) => onRule(e.target.value)}>
          <option value="">DevDisk decides</option><option value="always">Always by itself</option><option value="never">Never</option>
        </select>
      )}
      {here ? r.state !== "never" && <button className="btn small" disabled={busy} onClick={onInstall}>Install…</button>
        : <button className="btn small" onClick={onOpen}>{r.source === "macos" ? "Software Update" : r.source === "appstore" ? "App Store" : r.updates_itself ? "Open the app" : "Website"}</button>}
    </li>
  );
}

/** One update: first shows what comes along. Several: names them. */
function Ask({ asking: { rows, careful }, onCancel, onInstall }: { asking: Asking; onCancel: () => void; onInstall: () => void }) {
  const [touched, setTouched] = useState<UpdateTouched[] | null>(null);
  const [error, setError] = useState("");
  const one = careful ? null : rows[0];
  useEffect(() => { if (one) api.previewUpdate(one.id).then(setTouched).catch((e) => setError(String(e))); }, [one]);
  const risky = (touched ?? []).filter((t) => t.busy || t.server);
  return (
    <Modal title={one ? `Update ${one.title}?` : `Install ${count(rows.length, "update")}?`} onEscape={onCancel} actions={
      <>
        <button className="btn" onClick={onCancel}>Cancel</button>
        <button className="btn primary" disabled={!!one && !touched} onClick={onInstall}>{one ? "Update" : "Install"}</button>
      </>
    }>
      {one && !touched && !error && <Loading>Asking what else this changes</Loading>}
      {error && <Notice kind="bad">{error}</Notice>}
      {risky.length > 0 && <Notice kind="warn">{risky.map((t) => (t.busy ? `${t.name}: ${t.busy}.` : `${t.name} holds data or serves other programs.`)).join("\n")}{"\n"}What is running keeps the old version until you restart it.</Notice>}
      {!one && <p>One after the other. Anything that would touch a running program or a database is skipped.</p>}
      {touched && touched.length > 1 && <p>{count(touched.length, "program")} change, because they depend on each other.</p>}
      <ul className="list">
        {(one ? touched ?? [] : rows).map((t) => <li key={t.name}><div><strong>{"title" in t ? (t as UpdateRow).title : t.name}</strong></div><span className="row-date">{t.from} to {t.to}</span></li>)}
      </ul>
    </Modal>
  );
}
