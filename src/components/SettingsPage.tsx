/// Settings — each change is saved at once.

import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api } from "../lib/api";
import { loadSettings, saveSettings } from "../lib/settings";
import { AUTO_OPTIONS, AUTO_TEXT } from "../lib/updates";
import type { AccessState, AiProvider, AiStatus, AiTestResult, Settings } from "../lib/types";
import type { Toast } from "../App";
import { Modal, SimpleConfirm } from "./Dialogs";
import { Icon } from "./Icon";
import { Loading, Notice, PageHead, Segments, Spinner, Switch, Tag } from "./ui";

type Change = (patch: Partial<Settings>) => Promise<void>;

function Line({ title, desc, children }: { title: string; desc?: ReactNode; children: ReactNode }) {
  return <div className="set-row"><div><strong>{title}</strong>{desc && <span>{desc}</span>}</div>{children}</div>;
}

/** Saved when the field is left or Enter is pressed, not at every key. */
function TextField({ value, onSave, number, label, placeholder, list }: {
  value: string; onSave: (v: string) => void; number?: boolean; label: string; placeholder?: string; list?: string;
}) {
  const [v, setV] = useState(value);
  useEffect(() => setV(value), [value]);
  const done = () => { if (v !== value) onSave(v); };
  return <input className={`field${number ? " short" : ""}`} inputMode={number ? "numeric" : undefined} aria-label={label} list={list}
    value={v} placeholder={placeholder} spellCheck={false} onChange={(e) => setV(e.target.value)} onBlur={done}
    onKeyDown={(e) => { if (e.key === "Enter") done(); }} />;
}

export function SettingsPage({ onSay }: { onSay: (text: string, kind?: Toast["kind"]) => void }) {
  const [s, setS] = useState<Settings | null>(null);
  useEffect(() => { loadSettings(true).then(setS); }, []);

  const change: Change = async (patch) => {
    const next = { ...(await loadSettings()), ...patch };
    setS(next);
    try {
      await saveSettings(next);
      setS(await loadSettings(true)); // as the backend accepted it
    } catch (e) { onSay(`This was not saved: ${e}`, "bad"); setS(await loadSettings(true)); }
  };
  const num = (key: "large_file_min_mb" | "disk_alert_percent" | "junk_alert_gb") => (v: string) => {
    const n = Number(v.replace(",", "."));
    if (Number.isFinite(n)) void change({ [key]: Math.round(n) }); else onSay("Please enter a number.", "bad");
  };

  if (!s) return <Loading>Reading your settings</Loading>;
  return (
    <>
      <PageHead title="Settings" sub="Changes are saved right away." />

      <Access s={s} change={change} onSay={onSay} />

      <h2 className="set-title">Updates</h2>
      <div className="set">
        <Line title="Look for new versions by itself" desc="Homebrew, the App Store, npm, pnpm, macOS, and apps you installed yourself.">
          <Segments label="How often" value={s.update_check} onChange={(v) => void change({ update_check: v })} options={[["off", "Off"], ["daily", "Daily"], ["weekly", "Weekly"]]} />
        </Line>
        <Line title="Install without asking" desc={AUTO_TEXT[s.auto_update]}>
          <Segments label="Install without asking" value={s.auto_update} onChange={(v) => void change({ auto_update: v })} options={AUTO_OPTIONS} />
        </Line>
      </div>

      <h2 className="set-title">Menu bar and background</h2>
      <div className="set">
        <Line title="Keep running in the menu bar" desc="Closing the window, or ⌘Q, leaves DevDisk watching. ⌥⌘Q ends it completely.">
          <Switch on={s.keep_in_menu_bar} label="Keep running in the menu bar" onChange={(v) => void change({ keep_in_menu_bar: v })} />
        </Line>
        <Line title="Show free space next to the icon">
          <Switch on={s.menu_bar_text === "free"} label="Show free space" onChange={(v) => void change({ menu_bar_text: v ? "free" : "none" })} />
        </Line>
        <Line title="Look for junk by itself" desc="Only measures. It never removes anything.">
          <Segments label="How often" value={s.background_check} onChange={(v) => void change({ background_check: v })} options={[["off", "Off"], ["daily", "Daily"], ["weekly", "Weekly"]]} />
        </Line>
        <Line title="Tell me when there is this much junk">
          <span className="set-unit"><TextField number label="Gigabytes" value={String(s.junk_alert_gb)} onSave={num("junk_alert_gb")} />GB</span>
        </Line>
        <Line title="Warn me when a drive is this full" desc="0 switches the warning off.">
          <span className="set-unit"><TextField number label="Percent" value={String(s.disk_alert_percent)} onSave={num("disk_alert_percent")} />%</span>
        </Line>
      </div>

      <h2 className="set-title">Look</h2>
      <div className="set">
        <Line title="Colours"><Segments label="Colours" value={s.theme} onChange={(v) => void change({ theme: v })} options={[["auto", "Like macOS"], ["light", "Light"], ["dark", "Dark"]]} /></Line>
      </div>

      <h2 className="set-title">Cleaning and searching</h2>
      <div className="set">
        <Line title="Offer to empty the Trash after cleaning" desc="Ticks the option in the question before each clean. You can untick it there.">
          <Switch on={s.empty_trash_after_clean} label="Offer to empty the Trash" onChange={(v) => void change({ empty_trash_after_clean: v })} />
        </Line>
        <Line title="A file counts as large from"><span className="set-unit"><TextField number label="Megabytes" value={String(s.large_file_min_mb)} onSave={num("large_file_min_mb")} />MB</span></Line>
        <Line title="Folder to search first" desc="For large files, duplicates and the disk map. ~ is your home folder."><TextField label="Folder" value={s.scan_root} onSave={(v) => void change({ scan_root: v })} /></Line>
      </div>

      <Ai s={s} change={change} onSay={onSay} />
    </>
  );
}

// ── What DevDisk may do ──────────────────────────────────────────────────────

function Access({ s, change, onSay }: { s: Settings; change: Change; onSay: (text: string, kind?: Toast["kind"]) => void }) {
  const [a, setA] = useState<AccessState | null>(null);
  const load = () => { api.accessState().then(setA).catch(() => {}); };
  useEffect(() => {
    load();
    // permissions are given in another window; notice them on the way back
    window.addEventListener("focus", load);
    return () => window.removeEventListener("focus", load);
  }, []);
  const pane = (id: string) => () => { api.openSettingsPane(id).catch((e) => onSay(String(e), "bad")); };
  return (
    <>
      <h2 className="set-title">What DevDisk may do</h2>
      <div className="set">
        <Line title="Start at login" desc={a && !a.installed ? "This copy is not in Applications, so macOS cannot start it at login."
          : "Starts without a window, at the priority macOS gives to apps you work in, and comes back after a crash."}>
          {a?.login_item && <Tag tone="good">set up</Tag>}
          <Switch on={s.open_at_login && s.keep_in_menu_bar} disabled={!s.keep_in_menu_bar || !!(a && !a.installed)} label="Start at login"
            onChange={(v) => void change({ open_at_login: v }).then(load)} />
        </Line>
        <Line title="Full Disk Access" desc="Lets it see and clean Mail, Safari and other apps' data. Only you can switch it on: add DevDisk to the list, then reopen it.">
          {a?.full_disk_access ? <Tag tone="good">allowed</Tag> : <button className="btn primary" onClick={pane("SystemPolicyAllFiles")}>Open settings</button>}
        </Line>
        <Line title="Change other apps" desc="Used to uninstall and update apps. macOS asks the first time.">
          <button className="btn" onClick={pane("SystemPolicyAppBundles")}>Open settings</button>
        </Line>
        <Line title="Administrator" desc="System files, system services and apps for all users. macOS asks for your password each time, and DevDisk never sees it. A standing right would hand the whole Mac to any program that can reach DevDisk.">
          <Tag>asks each time</Tag>
        </Line>
      </div>
    </>
  );
}

// ── AI ───────────────────────────────────────────────────────────────────────

function Ai({ s, change, onSay }: { s: Settings; change: Change; onSay: (text: string, kind?: Toast["kind"]) => void }) {
  const [status, setStatus] = useState<AiStatus | null>(null);
  const [models, setModels] = useState<string[]>([]);
  const [log, setLog] = useState<string[]>([]);
  const [busy, setBusy] = useState<"" | "install" | "test" | "models" | "remove">("");
  const [test, setTest] = useState<AiTestResult | null>(null);
  const [editing, setEditing] = useState<AiProvider | null>(null);
  const [asking, setAsking] = useState<"" | "install" | "remove">("");
  const load = () => api.aiStatus().then(setStatus).catch((e) => onSay(String(e), "bad"));

  useEffect(() => {
    void load();
    const add = (e: { payload: string }) => setLog((p) => [...p.slice(-200), e.payload]);
    const off = [listen<string>("ai-log", add), listen<string>("install-log", add)];
    return () => off.forEach((o) => o.then((f) => f()).catch(() => {}));
  }, []);

  async function doing(what: typeof busy, run: () => Promise<unknown>) {
    setBusy(what);
    try { await run(); } catch (e) { onSay(String(e), "bad"); }
    setBusy(""); void load();
  }
  const suggestions = [...new Set([...models, ...(status?.providers ?? []).filter((p) => p.connected && p.hint && p.kind !== "local" && p.kind !== "endpoint").map((p) => `${p.id}/${p.hint}`)])];
  const custom: AiProvider = { id: "", name: "Another provider", kind: "endpoint", hint: "", base: "", connected: false };

  return (
    <>
      <h2 className="set-title">AI</h2>
      <p className="dim" style={{ margin: "-6px 0 10px", maxWidth: "70ch" }}>
        Optional. Everything works without it. It can review the developer list and help the Assistant understand you. It cannot tick or remove anything.
      </p>
      <div className="set">
        <Line title="Use AI" desc="Through LiteLLM, which speaks to every provider. DevDisk can run its own copy, or use a server you already have.">
          <Segments label="AI" value={s.ai_mode} onChange={(v) => { setTest(null); void change({ ai_mode: v }); }} options={[["off", "Off"], ["managed", "On this Mac"], ["remote", "My server"]]} />
        </Line>

        {s.ai_mode === "managed" && status && !status.installed && (
          <Line title="LiteLLM is not installed" desc={`Version ${status.pinned_version} and the Python parts it needs come from pypi.org, into ~/.devdisk/litellm. Nothing else on this Mac is changed.`}>
            <button className="btn primary" disabled={!!busy || !status.can_install} onClick={() => setAsking("install")}>{busy === "install" ? <><Spinner />Installing…</> : "Install LiteLLM…"}</button>
          </Line>
        )}
        {s.ai_mode === "managed" && status?.installed && (
          <Line title={`LiteLLM ${status.version}`} desc={status.running ? "Running, reachable only from this Mac. It stops when it is not used." : "Starts when it is needed, and only this Mac can reach it."}>
            <button className="btn" disabled={!!busy} onClick={() => setAsking("remove")}>Remove…</button>
          </Line>
        )}
        {s.ai_mode === "managed" && (
          <div className="set-row" style={{ display: "block" }}>
            <div style={{ marginBottom: 10 }}><strong>Providers</strong><span>Connect one or more. Keys stay in a private file on this Mac and are sent only to that provider.</span></div>
            <div className="providers">
              {(status?.providers ?? []).map((p) => (
                <button key={p.id} className={`provider${p.connected ? " on" : ""}`} onClick={() => { setLog([]); setEditing(p); }}>
                  <span>{p.name}</span>{p.connected && <Icon name="check" size={16} />}
                </button>
              ))}
              <button className="provider" onClick={() => setEditing(custom)}><span>Another…</span><Icon name="plus" size={15} /></button>
            </div>
          </div>
        )}

        {s.ai_mode === "remote" && (
          <>
            <Line title="Address" desc="Of your LiteLLM server."><TextField label="Address" value={s.litellm_url} placeholder="https://litellm.example.com" onSave={(v) => void change({ litellm_url: v })} /></Line>
            <Line title="Key" desc={status?.remote_key ? "A key is saved." : "If your server needs one."}>
              <KeyField onSave={async (key) => { try { await api.aiConnect("_remote", key, s.litellm_url); onSay("The key was saved."); } catch (e) { onSay(String(e), "bad"); } void load(); }} />
              {status?.remote_key && <button className="btn" onClick={() => void doing("", () => api.aiDisconnect("_remote"))}>Forget</button>}
            </Line>
          </>
        )}

        {s.ai_mode !== "off" && (
          <>
            <Line title="Model" desc="Provider and model, as LiteLLM writes it, like chatgpt/gpt-6.1-sol or anthropic/claude-sonnet-5-6.">
              <TextField label="Model" list="ai-models" value={s.ai_model} placeholder="provider/model" onSave={(v) => { setTest(null); void change({ ai_model: v }); }} />
              <datalist id="ai-models">{suggestions.map((m) => <option key={m} value={m} />)}</datalist>
              <button className="btn" disabled={!!busy} onClick={() => void doing("models", async () => { const m = await api.aiModels(); setModels(m); onSay(m.length > 0 ? `${m.length} models found. Type in the field to see them.` : "The server names no models. Type one yourself.", "info"); })}>{busy === "models" ? <Spinner /> : "List"}</button>
            </Line>
            <Line title="Try it" desc="Sends one short question. The first time can take a minute while LiteLLM starts.">
              <button className="btn" disabled={!!busy || !s.ai_model} onClick={() => void doing("test", async () => setTest(await api.aiTest()))}>{busy === "test" ? <><Spinner />Asking…</> : "Send a test"}</button>
            </Line>
            {test && <Notice kind={test.ok ? "good" : "bad"}>{test.detail}{test.ok ? ` in ${test.seconds.toFixed(1)} seconds.` : ""}</Notice>}
            <Line title="Let it help the Assistant" desc="Only a message DevDisk cannot place itself is sent, without file names or results.">
              <Switch on={s.assistant_uses_ai} label="Let AI help the Assistant" onChange={(v) => void change({ assistant_uses_ai: v })} />
            </Line>
          </>
        )}
      </div>
      {busy === "install" && log.length > 0 && <Log lines={log} />}

      {asking === "install" && (
        <SimpleConfirm title="Install LiteLLM?" confirmLabel="Install" danger={false} onCancel={() => setAsking("")}
          onConfirm={() => { setAsking(""); setLog([]); void doing("install", api.aiInstall); }}>
          This downloads LiteLLM {status?.pinned_version} and its parts from pypi.org{" "}(the tool “uv” does it, and is installed with Homebrew if it is missing). It goes into DevDisk's own folder and can be removed here.
        </SimpleConfirm>
      )}
      {asking === "remove" && (
        <SimpleConfirm title="Remove LiteLLM?" confirmLabel="Remove" onCancel={() => setAsking("")} onConfirm={() => { setAsking(""); void doing("remove", api.aiUninstall); }}>
          Your keys stay saved. You can install it again at any time.
        </SimpleConfirm>
      )}
      {editing && <ProviderDialog p={editing} installed={!!status?.installed} log={log} onClose={() => { setEditing(null); void load(); }} onLog={() => setLog([])} />}
    </>
  );
}

function KeyField({ onSave }: { onSave: (key: string) => Promise<void> }) {
  const [key, setKey] = useState("");
  return (
    <>
      <input type="password" className="field" value={key} placeholder="Paste the key" aria-label="Key" autoComplete="off" onChange={(e) => setKey(e.target.value)} />
      <button className="btn" disabled={!key.trim()} onClick={() => { void onSave(key); setKey(""); }}>Save</button>
    </>
  );
}

function Log({ lines }: { lines: string[] }) {
  const box = useRef<HTMLPreElement>(null);
  useEffect(() => { box.current?.scrollTo(0, box.current.scrollHeight); }, [lines]);
  return <pre ref={box} className="log" role="log">{lines.join("\n")}</pre>;
}

function ProviderDialog({ p, installed, log, onClose, onLog }: {
  p: AiProvider; installed: boolean; log: string[]; onClose: () => void; onLog: () => void;
}) {
  const [id, setId] = useState(p.id);
  const [key, setKey] = useState("");
  const [base, setBase] = useState(p.base || (p.kind === "local" ? p.hint : ""));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const link = log.join(" ").match(/https:\/\/[^\s"'<>]+/)?.[0];

  async function run(what: () => Promise<void>) {
    setBusy(true); setError("");
    try { await what(); onClose(); } catch (e) { setError(String(e)); setBusy(false); }
  }
  const login = p.kind === "login";
  const ready = id.trim() && (p.kind === "local" ? base.trim() : p.kind === "key" ? key.trim() || p.connected : (key.trim() || p.connected || base.trim()));
  return (
    <Modal title={p.name} onEscape={onClose} actions={
      <>
        <button className="btn" onClick={onClose}>{busy && login ? "Close" : "Cancel"}</button>
        {p.connected && <button className="btn" disabled={busy} onClick={() => void run(() => api.aiDisconnect(p.id))}>{login ? "Sign out" : "Forget"}</button>}
        {login
          ? <button className="btn primary" disabled={busy || !installed} onClick={() => { onLog(); void run(() => api.aiSignIn(p.id)); }}>{busy ? <><Spinner />Waiting for you…</> : p.connected ? "Sign in again" : "Sign in"}</button>
          : <button className="btn primary" disabled={busy || !ready} onClick={() => void run(() => api.aiConnect(id.trim(), key, base))}>Save</button>}
      </>
    }>
      <div className="form">
        {login && (
          <>
            <p>{p.id === "chatgpt" ? "Uses the ChatGPT plan you already pay for, without an API key." : "Uses your GitHub Copilot plan."} You sign in on the provider's own page with a short code. DevDisk never sees your password.</p>
            {!installed && <Notice kind="warn">Install LiteLLM first.</Notice>}
            {log.length > 0 && <Log lines={log} />}
            {link && busy && <button className="btn" onClick={() => { openUrl(link).catch((e) => setError(String(e))); }}><Icon name="finder" size={15} />Open the sign-in page</button>}
          </>
        )}
        {!login && !p.id && <label><span>LiteLLM name of the provider</span><input className="field" value={id} placeholder="sambanova" spellCheck={false} onChange={(e) => setId(e.target.value)} /></label>}
        {!login && p.kind !== "local" && (
          <label><span>Key</span><input type="password" className="field" value={key} autoComplete="off" placeholder={p.connected ? "Saved. Paste a new one to replace it." : "Paste the key"} onChange={(e) => setKey(e.target.value)} /></label>
        )}
        {(p.kind === "local" || p.kind === "endpoint") && <label><span>Address{p.kind === "endpoint" && !p.id ? " (if it needs one)" : ""}</span><input className="field" value={base} placeholder={p.hint} spellCheck={false} onChange={(e) => setBase(e.target.value)} /></label>}
        {error && <Notice kind="bad">{error}</Notice>}
      </div>
    </Modal>
  );
}
