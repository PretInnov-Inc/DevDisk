/// Startup & permissions — everything that starts by itself, and what each
/// app may use. What macOS lets a program change can be changed here; the
/// rest is shown read-only with the way to the right settings page.

import { useEffect, useMemo, useState } from "react";
import { api } from "../lib/api";
import { count, shortPath } from "../lib/format";
import type { AppPermissions, AppRow, Permission, PermissionList, StartupItem, StartupJob, StartupList } from "../lib/types";
import { Modal, SimpleConfirm } from "./Dialogs";
import { Icon } from "./Icon";
import { AppIcon, Empty, Loading, Notice, PageHead, SearchField, Segments, Spinner, Switch, Tag } from "./ui";

const KINDS: [StartupItem["kind"], string, string][] = [
  ["login", "Opens at login", "Apps that open when you log in."],
  ["agent", "Background programs", "Run for you without a window."],
  ["daemon", "System services", "Run with full rights for every user. Changes need an administrator."],
  ["app_part", "Background parts of apps", "Come with an app. Only macOS can switch them."],
  ["cron", "Timed jobs", "Lines in your crontab."],
  ["extension", "Extensions", "Drivers and network filters. Only macOS can switch them."],
];

export function StartupPage() {
  const [tab, setTab] = useState<"startup" | "permissions">("startup");
  return (
    <>
      <PageHead title="Startup & permissions"
        sub={tab === "startup" ? "Everything besides macOS itself that starts without you asking." : "What each app may use, and what it says it needs it for."}>
        <Segments label="Show" value={tab} onChange={setTab} options={[["startup", "Starts by itself"], ["permissions", "App permissions"]]} />
      </PageHead>
      <div hidden={tab !== "startup"}><Startup /></div>
      {tab === "permissions" && <Permissions />}
    </>
  );
}

// ── Startup ──────────────────────────────────────────────────────────────────

type Filter = "all" | "on" | "problem";

function Startup() {
  const [list, setList] = useState<StartupList | null>(null);
  const [error, setError] = useState("");
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [busy, setBusy] = useState("");
  const [removing, setRemoving] = useState<StartupItem | null>(null);
  const [job, setJob] = useState<StartupJob | null>(null);
  const [adding, setAdding] = useState(false);

  const load = (ask = false) => api.listStartup(ask).then(setList).catch((e) => setError(String(e)));
  async function showAll() { setBusy("all"); setError(""); await load(true); setBusy(""); }
  useEffect(() => { void load(); }, []);

  async function change(id: string, what: () => Promise<void>) {
    setBusy(id); setError("");
    try { await what(); } catch (e) { setError(String(e)); }
    await load(); // show what is really set now, not what was asked for
    setBusy("");
  }

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (list?.items ?? []).filter((i) =>
      (filter === "all" || (filter === "on" ? i.on : !!i.problem))
      && (!q || `${i.name} ${i.maker} ${i.program} ${i.path}`.toLowerCase().includes(q)));
  }, [list, query, filter]);

  if (!list) return error ? <Notice kind="bad" action={<button className="link" onClick={() => void load()}>Try again</button>}>{error}</Notice> : <Loading>Asking macOS what starts by itself</Loading>;
  const problems = list.items.filter((i) => i.problem).length;
  return (
    <>
      <div className="toolbar">
        <SearchField value={query} onChange={setQuery} placeholder="Find a program" />
        <Segments label="Filter" value={filter} onChange={setFilter} options={[
          ["all", `All ${list.items.length}`], ["on", `On ${list.items.filter((i) => i.on).length}`], ["problem", `Broken ${problems}`],
        ]} />
        <span className="grow" />
        <button className="btn" onClick={() => setAdding(true)}><Icon name="plus" size={15} />Open an app at login</button>
        <button className="btn" onClick={() => setJob({ id: null, name: "", command: "", every_minutes: 60, at_login: false })}><Icon name="plus" size={15} />Run a command</button>
      </div>
      {error && <Notice kind="bad">{error}</Notice>}
      {!list.complete && (
        <Notice action={<button className="link" disabled={!!busy} onClick={() => void showAll()}>{busy === "all" ? "Waiting for the password…" : "Show them too…"}</button>}>
          Apps that open at login, and parts that apps registered with macOS, are not in this list yet. macOS asks for an administrator password to show them.
        </Notice>
      )}
      {list.warnings.map((w) => <Notice key={w} kind="warn">{w}</Notice>)}
      {KINDS.map(([kind, title, desc]) => {
        const items = shown.filter((i) => i.kind === kind);
        return items.length > 0 && (
          <section key={kind} className="group">
            <h2>{title}</h2><p className="dim" style={{ margin: "-6px 0 9px" }}>{desc}</p>
            <ul className="panel-list">
              {items.map((i) => (
                <li key={i.id} className="row">
                  <AppIcon path={i.app} size={30} />
                  <div className="row-main">
                    <div className="row-name">{i.name}
                      {i.running && <Tag tone="good">running</Tag>}
                      {i.scope === "everyone" && <Tag>all users</Tag>}
                      {i.needs_admin && (i.can_switch || i.can_remove) && <Tag>administrator</Tag>}
                    </div>
                    <div className="row-note">{[i.when, i.maker && `by ${i.maker}`].filter(Boolean).join(", ")}</div>
                    <div className="row-path" title={i.program || i.path}>{shortPath(i.program || i.path)}</div>
                    {i.problem && <div className="row-why">{i.problem}</div>}
                    {i.locked && <div className="row-note">{i.locked}</div>}
                  </div>
                  {busy === i.id ? <Spinner /> : null}
                  {i.job && <button className="btn small" disabled={!!busy} onClick={() => setJob(i.job)}>Edit</button>}
                  {i.can_remove && <button className="tool" disabled={!!busy} title="Remove" aria-label={`Remove ${i.name}`} onClick={() => setRemoving(i)}><Icon name="trash" size={16} /></button>}
                  {i.can_switch
                    ? <Switch on={i.on} disabled={!!busy} label={`${i.name} starts by itself`} onChange={(on) => void change(i.id, () => api.switchStartup(i.id, on))} />
                    : i.kind === "login" ? null
                    : <button className="btn small" onClick={() => { api.openSettingsPane("login-items").catch((e) => setError(String(e))); }}>{i.on ? "On" : "Off"}, change in Settings</button>}
                </li>
              ))}
            </ul>
          </section>
        );
      })}
      {shown.length === 0 && <Empty icon="bolt" title={filter === "problem" ? "Nothing is broken" : "Nothing found"} />}

      {removing && (
        <SimpleConfirm title={`Remove ${removing.name}?`} confirmLabel="Remove" onCancel={() => setRemoving(null)}
          onConfirm={() => { const i = removing; setRemoving(null); void change(i.id, () => api.removeStartup(i.id)); }}>
          {removing.kind === "login" ? "The app stays. It only stops opening at login."
            : removing.kind === "cron" ? "The line is taken out of your crontab. The previous version is saved in ~/.devdisk."
            : "It is stopped and the file that starts it moves to the Trash. The program itself stays. Switching it off is enough if you may want it again."}
          {removing.needs_admin && " macOS will ask for an administrator password."}
        </SimpleConfirm>
      )}
      {adding && <PickApp onCancel={() => setAdding(false)} onPick={(path) => { setAdding(false); void change("new", () => api.addLoginItem(path)); }} />}
      {job && <JobForm job={job} onCancel={() => setJob(null)} onSaved={() => { setJob(null); void load(); }} />}
    </>
  );
}

function PickApp({ onPick, onCancel }: { onPick: (path: string) => void; onCancel: () => void }) {
  const [apps, setApps] = useState<AppRow[] | null>(null);
  const [query, setQuery] = useState("");
  useEffect(() => { api.listApps().then((a) => setApps([...a].sort((x, y) => x.name.localeCompare(y.name)))).catch(() => setApps([])); }, []);
  const shown = (apps ?? []).filter((a) => a.name.toLowerCase().includes(query.trim().toLowerCase()));
  return (
    <Modal title="Which app should open at login?" onEscape={onCancel} actions={<button className="btn" onClick={onCancel}>Cancel</button>}>
      <SearchField value={query} onChange={setQuery} placeholder="Find an app" />
      <div className="list" style={{ marginTop: 12 }}>
        {!apps && <Loading>Reading your apps</Loading>}
        {shown.map((a) => <button key={a.path} className="row" onClick={() => onPick(a.path)}><AppIcon path={a.path} size={26} /><span className="row-main">{a.name}</span></button>)}
      </div>
    </Modal>
  );
}

const EVERY: [number, string][] = [[0, "Not repeated"], [5, "Every 5 minutes"], [15, "Every 15 minutes"], [30, "Every 30 minutes"], [60, "Every hour"], [360, "Every 6 hours"], [1440, "Every day"]];

function JobForm({ job, onCancel, onSaved }: { job: StartupJob; onCancel: () => void; onSaved: () => void }) {
  const [j, setJ] = useState(job);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const idle = !j.at_login && j.every_minutes === 0;
  async function save() {
    setBusy(true); setError("");
    try { await api.saveStartupJob(j); onSaved(); } catch (e) { setError(String(e)); setBusy(false); }
  }
  const every = EVERY.some(([m]) => m === j.every_minutes) ? EVERY : [...EVERY, [j.every_minutes, `Every ${j.every_minutes} minutes`] as [number, string]];
  return (
    <Modal title={job.id ? "Change this job" : "Run a command by itself"} onEscape={onCancel} actions={
      <>
        <button className="btn" onClick={onCancel}>Cancel</button>
        <button className="btn primary" disabled={busy || idle || !j.name.trim() || !j.command.trim()} onClick={() => void save()}>Save</button>
      </>
    }>
      <div className="form">
        <label><span>Name</span><input className="field" value={j.name} maxLength={60} onChange={(e) => setJ({ ...j, name: e.target.value })} /></label>
        <label><span>Command</span><textarea className="field" rows={3} value={j.command} spellCheck={false} placeholder="/usr/bin/say hello" onChange={(e) => setJ({ ...j, command: e.target.value })} /></label>
        <label><span>Repeat</span>
          <select className="field" value={j.every_minutes} onChange={(e) => setJ({ ...j, every_minutes: Number(e.target.value) })}>{every.map(([m, t]) => <option key={m} value={m}>{t}</option>)}</select></label>
        <label className="tickline"><input type="checkbox" className="check" checked={j.at_login} onChange={(e) => setJ({ ...j, at_login: e.target.checked })} />Also run it at login</label>
        <p className="dim">It runs with your own rights, not as administrator.</p>
        {error && <Notice kind="bad">{error}</Notice>}
      </div>
    </Modal>
  );
}

// ── Permissions ──────────────────────────────────────────────────────────────

const STATE: Record<Permission["state"], [string, "good" | "bad" | "warn" | undefined]> = {
  allowed: ["allowed", "good"], denied: ["denied", "bad"], limited: ["limited", "warn"], asks: ["may ask", undefined],
};

function Permissions() {
  const [list, setList] = useState<PermissionList | null>(null);
  const [error, setError] = useState("");
  const [by, setBy] = useState<"app" | "permission">("app");
  const [query, setQuery] = useState("");
  const [reset, setReset] = useState<{ app: AppPermissions; p: Permission } | null>(null);
  const load = () => api.listPermissions().then(setList).catch((e) => setError(String(e)));
  useEffect(() => { void load(); }, []);

  const q = query.trim().toLowerCase();
  const apps = (list?.apps ?? []).filter((a) => a.permissions.length > 0
    && (!q || a.name.toLowerCase().includes(q) || a.permissions.some((p) => p.label.toLowerCase().includes(q))));
  const services = [...new Map(apps.flatMap((a) => a.permissions.map((p) => [p.service, p.label] as const)))].sort((a, b) => a[1].localeCompare(b[1]));
  const open = (service: string) => { api.openSettingsPane(service).catch((e) => setError(String(e))); };

  const line = (app: AppPermissions, p: Permission, byApp: boolean) => {
    const [text, tone] = STATE[p.state];
    return (
      <li key={`${app.bundle_id}${p.service}`} className="row">
        {!byApp && <AppIcon path={app.path} size={26} />}
        <div className="row-main">
          <div className="row-name">{byApp ? p.label : app.name}<Tag tone={tone}>{text}</Tag></div>
          {p.why && <div className="row-note">“{p.why}”</div>}
        </div>
        {p.can_reset && <button className="btn small" onClick={() => setReset({ app, p })}>Take back…</button>}
        <button className="btn small" onClick={() => open(p.service)}>Change in Settings</button>
      </li>
    );
  };

  if (!list) return error ? <Notice kind="bad">{error}</Notice> : <Loading>Reading what your apps may use</Loading>;
  return (
    <>
      <Notice>Only you can grant a permission, in System Settings. macOS lets no program do that. DevDisk can take one back, and the app must then ask again.</Notice>
      {!(list.system_read && list.user_read) && (
        <Notice kind="warn" action={<button className="link" onClick={() => { api.openFullDiskAccessSettings().catch(() => {}); }}>Open settings</button>}>
          DevDisk needs Full Disk Access to see what you decided. Until then, “may ask” means the app is built to ask for it.
        </Notice>
      )}
      {error && <Notice kind="bad">{error}</Notice>}
      <div className="toolbar">
        <SearchField value={query} onChange={setQuery} placeholder="Find an app or a permission" />
        <Segments label="Group" value={by} onChange={setBy} options={[["app", "By app"], ["permission", "By permission"]]} />
      </div>
      <div className="folds">
        {by === "app"
          ? apps.map((a) => <Fold key={a.bundle_id} icon={<AppIcon path={a.path} size={28} />} title={a.name} sub={a.permissions.map((p) => p.label).join(", ")} n={count(a.permissions.length, "permission")}>{a.permissions.map((p) => line(a, p, true))}</Fold>)
          : services.map(([s, label]) => {
            const users = apps.flatMap((a) => a.permissions.filter((p) => p.service === s).map((p) => ({ a, p })));
            return <Fold key={s} icon={<Icon name="key" />} title={label} sub={users.map((u) => u.a.name).join(", ")} n={count(users.length, "app")}>{users.map((u) => line(u.a, u.p, false))}</Fold>;
          })}
      </div>
      {apps.length === 0 && <Empty icon="key" title="Nothing found" />}
      {reset && (
        <SimpleConfirm title={`Take back ${reset.p.label} from ${reset.app.name}?`} confirmLabel="Take back" onCancel={() => setReset(null)}
          onConfirm={() => { const r = reset; setReset(null); setError(""); api.resetPermission(r.p.service, r.app.bundle_id).then(load).catch((e) => setError(String(e))); }}>
          macOS forgets your decision. {reset.app.name} has to ask again the next time it wants this. Quit and reopen the app for it to take effect.
        </SimpleConfirm>
      )}
    </>
  );
}

function Fold({ icon, title, sub, n, children }: { icon: React.ReactNode; title: string; sub: string; n: string; children: React.ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="fold">
      <div className="fold-head">
        <button type="button" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          {icon}<span className="fold-text"><strong>{title}</strong><span className="row-path">{sub}</span></span>
          <span className="fold-size"><span>{n}</span></span><Icon name="chevron" size={16} className="turn" />
        </button>
      </div>
      {open && <ul className="rows">{children}</ul>}
    </div>
  );
}
