/// Assistant — say what you want, look at what it found, decide.
///
/// A message is matched to a fixed ability on this Mac (lib/intent.ts). Only
/// a message that matches nothing goes to the AI engine, and only if that is
/// switched on in Settings. Whatever is typed, removing something always
/// passes through the confirmation dialog that lists it.
///
/// Result cards read the live scan results, so an old card in the
/// conversation never offers something that is already gone.

import { createContext, useContext, useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../lib/api";
import { count, fmt, shortPath, timeAgo } from "../lib/format";
import { driveIn, onTopic, understand } from "../lib/intent";
import type { Ability, Topic } from "../lib/intent";
import { allItems, bytes, explain, sizeLabel } from "../lib/junk";
import type { JunkItem, JunkSection } from "../lib/junk";
import { ALL_PARTS, DEVELOPER_PARTS, SYSTEM_PARTS, useScans } from "../lib/scans";
import type { Part } from "../lib/scans";
import { loadSettings } from "../lib/settings";
import type { ExecReport, RestoreEntry } from "../lib/types";
import { Icon } from "./Icon";
import { JunkSections, useJunkCleaner } from "./JunkList";
import { CleanPair, Meter, Notice, PageHead, Spinner } from "./ui";
import type { Page } from "./Sidebar";

// ── Conversation ─────────────────────────────────────────────────────────────

interface Query {
  title: string;
  parts: Part[];
  area: "all" | "system" | "developer";
  topics?: Topic[];
  /** Only this drive ("*" = every drive but the startup disk). */
  mount?: string;
  /** Bytes the user wants to free. */
  goal?: number;
}

type Card =
  | { type: "found"; query: Query }
  | { type: "decide"; query: Query; ids: string[]; at: number }
  | { type: "space" } | { type: "trash" } | { type: "history" } | { type: "repair" }
  | { type: "open"; page: Page; label: string };

interface Message { id: number; from: "you" | "tool"; text?: string; card?: Card; replies?: string[] }

interface Chat {
  messages: Message[];
  thinking: boolean;
  send: (text: string) => void;
  say: (m: Omit<Message, "id" | "from">) => void;
  setCard: (id: number, card: Card) => void;
}
const ChatContext = createContext<Chat | null>(null);
export const useChat = () => useContext(ChatContext)!;

const HELP = "Tell me what you want in your own words. For example: “free up 20 GB”, “what is on the Dev drive”, “how much is Docker using”, “clean everything except node_modules” or “don't touch my downloads”. I look first and show you a list. Nothing is removed until you confirm it.";
const START = ["Check everything", "Developer caches", "System and user files", "Other drives", "How full are my disks?"];

const QUERIES: Partial<Record<Ability, Query>> = {
  deep: { title: "Everything, on every drive", parts: ALL_PARTS, area: "all" },
  system: { title: "System and user files", parts: SYSTEM_PARTS, area: "system" },
  developer: { title: "Developer files", parts: DEVELOPER_PARTS, area: "developer" },
  drives: { title: "Other drives", parts: ["drives", "inventory"], area: "all", mount: "*" },
};

const LINKS: Partial<Record<Ability, { page: Page; label: string; text: string }>> = {
  large: { page: "large-files", label: "Open Large files", text: "Large files are your own files, so I don't pick any for you. This page finds the biggest and the oldest ones on any drive." },
  duplicates: { page: "duplicates", label: "Open Duplicates", text: "This page finds identical copies. One copy always stays." },
  apps: { page: "apps", label: "Open Apps", text: "Choose an app there and I'll show every file that belongs to it before anything is removed." },
};

/** Sections a question is about, straight from the live results. */
function select(all: { system: JunkSection[]; developer: JunkSection[] }, q: Query): JunkSection[] {
  const pool = q.area === "all" ? [...all.system, ...all.developer] : all[q.area];
  const onDrive = (i: JunkItem) => {
    if (!q.mount) return true;
    const real = i.how === "tool" ? i.note ?? "" : i.path;
    return q.mount === "*" ? real.startsWith("/Volumes/") : real.startsWith(q.mount + "/");
  };
  return pool
    .map((s) => ({ ...s, items: s.items.filter((i) => onDrive(i) && (!q.topics || onTopic(q.topics, s.id, i.name, i.path))) }))
    .filter((s) => s.items.length > 0);
}

const undecided = (items: JunkItem[]) => items.filter((i) => i.safety === "review" && !i.inUse);

/** The questions worth asking: the biggest first, and not hundreds of them. */
const toAsk = (items: JunkItem[]) =>
  undecided(items).filter((i) => i.size >= 10_000_000 || !i.sizeKnown).sort((a, b) => b.size - a.size).slice(0, 20);

function reportText(r: ExecReport): string {
  const n = r.trashed + r.removed;
  const problems = r.failed > 0 ? ` ${r.failed} could not be removed; the reasons are in the result list.` : "";
  if (r.dry_run) {
    return n === 0 ? `Preview finished. Nothing would be removed.${problems}`
      : `Preview finished: ${count(n, "item")}, ${fmt(r.freed_bytes)}. Nothing was changed.${problems}`;
  }
  if (n === 0) return `${r.skipped > 0 && r.failed === 0 ? "Done." : "Nothing was removed."}${problems}`;
  return `Done: ${count(n, "item")} cleaned, ${fmt(r.freed_bytes)}.`
    + (r.trashed > 0 ? " What went to the Trash takes up space until the Trash is emptied." : "") + problems;
}

export function ChatProvider({ children }: { children: ReactNode }) {
  const scans = useScans();
  const cleaner = useJunkCleaner();
  const [messages, setMessages] = useState<Message[]>([]);
  const [thinking, setThinking] = useState(false);
  const nextId = useRef(1);

  const add = (m: Omit<Message, "id">) => setMessages((p) => [...p, { ...m, id: nextId.current++ }]);
  const say: Chat["say"] = (m) => add({ ...m, from: "tool" });
  const setCard: Chat["setCard"] = (id, card) => setMessages((p) => p.map((m) => (m.id === id ? { ...m, card } : m)));

  /** The question the conversation is currently about. */
  const current = (): Query | null => {
    for (const m of [...messages].reverse()) if (m.card?.type === "found" || m.card?.type === "decide") return m.card.query;
    return null;
  };

  function find(query: Query, again = false) {
    const missing = query.parts.filter((p) => again || !scans.data[p]);
    if (missing.length > 0) void scans.scan(missing);
    say({ card: { type: "found", query } });
  }

  function spare(topics: Topic[]) {
    const all = [...scans.sections.system, ...scans.sections.developer];
    scans.tick(all.flatMap((s) => s.items.filter((i) => onTopic(topics, s.id, i.name, i.path))), false);
    scans.setSpared([...scans.spared.filter((x) => !topics.some((y) => y.id === x.id)), ...topics]);
  }

  function run(ability: Ability, goal?: number) {
    const query = QUERIES[ability];
    const link = LINKS[ability];
    if (query) find({ ...query, goal });
    else if (link) say({ text: link.text, card: { type: "open", page: link.page, label: link.label } });
    else if (ability === "admin") {
      if (!scans.data.admin) void scans.scan(["admin"]);
      say({ card: { type: "repair" } });
    } else if (ability === "help") say({ text: HELP, replies: START });
    else if (ability === "space" || ability === "trash" || ability === "history") say({ card: { type: ability } });
  }

  async function answer(text: string) {
    const intent = understand(text);
    const query = current();
    const mount = driveIn(text, scans.stats?.volumes ?? []);

    if (intent.kind === "leave") {
      if (intent.all) {
        const everything = allItems([...scans.sections.system, ...scans.sections.developer]);
        scans.tick(everything, false);
        say({ text: "Understood. Nothing will be cleaned, and I have unticked everything. I only look until you say otherwise.", replies: START.slice(0, 2) });
      } else {
        spare(intent.topics);
        say({ text: `I'll leave ${intent.topics.map((x) => x.label).join(" and ")} alone. You can still tick single items yourself.` });
      }
      return;
    }
    if (intent.kind === "ability" || intent.kind === "find") {
      if (intent.except.length > 0) spare(intent.except);
      if (intent.kind === "find") {
        const area = intent.topics.every((x) => x.scope === "system") ? "system"
          : intent.topics.every((x) => x.scope === "developer") ? "developer" : "all";
        const parts = area === "system" ? SYSTEM_PARTS : area === "developer" ? DEVELOPER_PARTS : ALL_PARTS;
        const label = intent.topics.map((x) => x.label).join(" and ");
        find({ title: label[0].toUpperCase() + label.slice(1), parts, area, topics: intent.topics, mount: mount ?? undefined });
      } else if (mount && QUERIES[intent.id]) {
        const name = scans.stats!.volumes.find((v) => v.mount === mount)!.name;
        find({ ...QUERIES[intent.id]!, parts: ["drives", "inventory"], title: `The ${name} drive`, mount });
      } else run(intent.id, intent.goal);
      return;
    }
    if (mount) {
      const v = scans.stats!.volumes.find((x) => x.mount === mount)!;
      find({ title: `The ${v.name} drive`, parts: ["drives", "inventory"], area: "all", mount });
      return;
    }
    if (intent.kind === "preview" || intent.kind === "clean") {
      const picked = query ? allItems(select(scans.sections, query)).filter(scans.isTicked) : [];
      if (!query) say({ text: "I have not looked at anything yet. Where should I start?", replies: START });
      else if (picked.length === 0) say({ text: "Nothing is ticked, so there is nothing to clean. Shall we go through the open questions?", replies: ["Go through them"] });
      else clean(picked, intent.kind === "preview");
      return;
    }
    if (intent.kind === "rescan") {
      if (query) find(query, true); else run("deep");
      return;
    }
    if (intent.kind === "decide") {
      if (query) decide(query); else run("deep");
      return;
    }
    setThinking(true);
    let id = "unknown";
    let failed = "";
    try { id = await api.assistantInterpret(text); } catch (e) { failed = ` The AI engine could not help either: ${String(e).slice(0, 160)}`; }
    setThinking(false);
    if (id === "unknown") say({ text: `I did not understand that, so I did nothing.${failed} You can ask for one of these:`, replies: START });
    else run(id as Ability);
  }

  function decide(query: Query) {
    const items = toAsk(allItems(select(scans.sections, query)).filter((i) => !scans.isTicked(i)));
    if (items.length === 0) say({ text: "There is nothing left to decide here." });
    else say({ card: { type: "decide", query, ids: items.map((i) => i.id), at: 0 } });
  }

  function clean(items: JunkItem[], dryRun: boolean) {
    if (cleaner.busy) { say({ text: "The previous run is not finished yet." }); return; }
    cleaner.start(items, dryRun, {
      onReport: (r) => say({
        text: reportText(r),
        replies: r.dry_run ? (r.trashed + r.removed > 0 ? ["Clean them"] : undefined) : r.trashed > 0 ? ["Show the Trash"] : undefined,
      }),
    });
  }

  const send = (raw: string) => {
    const text = raw.trim();
    if (!text || thinking) return;
    add({ from: "you", text });
    void answer(text);
  };
  return <ChatContext.Provider value={{ messages, thinking, send, say, setCard }}>{children}</ChatContext.Provider>;
}

// ── Cards ────────────────────────────────────────────────────────────────────

const PART_LABEL: Record<Part, string> = {
  system: "Logs, app caches and temporary files",
  user: "Browsers, downloads and mail",
  drives: "Connected drives",
  admin: "macOS system files",
  tools: "Package managers",
  inventory: "Projects and toolchains",
};

function Progress({ parts }: { parts: Part[] }) {
  const { running } = useScans();
  const [stopping, setStopping] = useState(false);
  return (
    <div className="steps">
      {parts.map((p) => (
        <span key={p} className={`step${running.has(p) ? " on" : ""}`}>{running.has(p) ? <Spinner size={14} /> : <Icon name="check" size={14} />}{PART_LABEL[p]}</span>
      ))}
      <button className="btn small" disabled={stopping} onClick={() => {
        setStopping(true);
        parts.forEach((p) => { if (p !== "admin" && p !== "tools") api.cancelScan(p).catch(() => {}); });
      }}>{stopping ? "Stopping…" : "Stop"}</button>
    </div>
  );
}

function CleanButtons({ items }: { items: JunkItem[] }) {
  const { say } = useChat();
  const cleaner = useJunkCleaner();
  return <CleanPair verb="Clean" bytes={bytes(items)} disabled={items.length === 0} busy={cleaner.busy}
    onRun={(dry) => cleaner.start(items, dry, { onReport: (r) => say({ text: reportText(r) }) })} />;
}

function Found({ query }: { query: Query }) {
  const { data, running, errors, sections, isTicked, scan } = useScans();
  const { send } = useChat();
  const [open, setOpen] = useState(false);
  const busy = query.parts.filter((p) => running.has(p));
  const missing = query.parts.filter((p) => !data[p] && !running.has(p) && !errors[p]);
  const list = select(sections, query);
  const items = allItems(list);
  const ticked = items.filter(isTicked);
  const inUse = items.filter((i) => i.inUse && !isTicked(i));
  const mine = undecided(items.filter((i) => !isTicked(i)));
  const ask = toAsk(mine);
  const skipped = (data.drives?.drives ?? []).filter((d) => d.volume.note
    && (!query.mount || query.mount === "*" || query.mount === d.volume.mount));
  const parts = [
    { items: ticked, label: "ticked", color: "var(--sun)" },
    { items: mine, label: "your decision", color: "var(--iris)" },
    { items: inUse, label: "in use, left alone", color: "var(--rest)" },
  ];

  return (
    <div className="chat-card">
      <h2>{query.title}</h2>
      {busy.length > 0 && <Progress parts={query.parts} />}
      {query.parts.filter((p) => errors[p]).map((p) => <Notice key={p} kind="warn">{PART_LABEL[p]} could not be checked: {errors[p]}</Notice>)}
      {data.inventory && query.parts.includes("inventory") && data.inventory.warnings.map((w) => <Notice key={w} kind="warn">{w}</Notice>)}
      {busy.length === 0 && missing.length > 0 && (
        <Notice action={<button className="link" onClick={() => void scan(missing)}>Continue</button>}>The check was stopped before it finished.</Notice>
      )}
      {items.length === 0 && busy.length === 0 && missing.length === 0 && <p>I found nothing to clean here.</p>}
      {items.length > 0 && (
        <>
          <div className="split" aria-hidden="true">{parts.filter((p) => bytes(p.items) > 0).map((p) => <div key={p.label} style={{ flex: bytes(p.items), background: p.color }} />)}</div>
          <div className="split-key">
            {parts.map((p) => <div key={p.label}><strong>{fmt(bytes(p.items))}</strong><span><i style={{ background: p.color }} />{p.label}, {count(p.items.length, "item")}</span></div>)}
          </div>
          {query.goal !== undefined && busy.length === 0 && (
            <p>{bytes(ticked) >= query.goal
              ? `The ticked items are enough for the ${fmt(query.goal)} you asked for.`
              : `You asked for ${fmt(query.goal)}. The ticked items are ${fmt(query.goal - bytes(ticked))} short${ask.length > 0 ? `; the biggest open question is ${ask[0].name} (${fmt(ask[0].size)})` : ""}.`}</p>
          )}
          <div className="chat-actions">
            <CleanButtons items={ticked} />
            {ask.length > 0 && <button className="btn" onClick={() => send("Go through them")}>Decide one by one</button>}
            <button className="link" aria-expanded={open} onClick={() => setOpen((o) => !o)}>{open ? "Hide the list" : "Show the list"}</button>
          </div>
          {open && <JunkSections sections={list} grouped={false} />}
        </>
      )}
      {skipped.map((d) => <p key={d.volume.mount} className="dim">{d.volume.name} was not checked: {d.volume.note}</p>)}
    </div>
  );
}

function Decide({ id, card }: { id: number; card: Extract<Card, { type: "decide" }> }) {
  const { sections, tick, isTicked } = useScans();
  const { setCard } = useChat();
  const items = allItems(select(sections, card.query));
  const item = items.find((i) => i.id === card.ids[card.at]);
  const next = (at = card.at + 1) => setCard(id, { ...card, at });

  // Cleaned or gone in the meantime: nothing to ask.
  useEffect(() => { if (!item && card.at < card.ids.length) next(); }, [item, card.at]);

  if (card.at >= card.ids.length || !item) {
    const mine = items.filter((i) => card.ids.includes(i.id) && isTicked(i));
    const all = items.filter(isTicked);
    return (
      <div className="chat-card">
        <p>You chose {mine.length} of {card.ids.length}, {fmt(bytes(mine))}. With the safe items that makes {fmt(bytes(all))}.</p>
        <div className="chat-actions"><CleanButtons items={all} /></div>
      </div>
    );
  }
  return (
    <div className="chat-card">
      <h2>Remove {item.name}? <span>{sizeLabel(item)}</span></h2>
      <div className="row-path" title={item.path}>{shortPath(item.path)}</div>
      <p>{explain(item)}{item.date ? ` Last changed ${item.date}.` : ""}</p>
      <div className="chat-actions">
        <button className="btn" onClick={() => { tick([item], false); next(); }}>Keep it</button>
        <button className="btn" onClick={() => { tick([item], true); next(); }}>Add to the clean</button>
        <button className="link" onClick={() => next(card.ids.length)}>Stop asking</button>
      </div>
      <p className="dim">Question {card.at + 1} of {card.ids.length}. This only ticks the item. Nothing is removed yet.</p>
    </div>
  );
}

function Space() {
  const { stats } = useScans();
  const { send } = useChat();
  if (!stats) return <div className="chat-card"><p>The drives are still being measured.</p></div>;
  return (
    <div className="chat-card">
      {stats.volumes.map((v) => (
        <div key={v.mount}>
          <strong>{v.name}</strong> <span className="dim">{fmt(v.free)} free of {fmt(v.total)}</span>
          <Meter value={v.used_percent} />
          {v.note && <p className="dim">{v.note}</p>}
        </div>
      ))}
      <div className="chat-actions"><button className="btn" onClick={() => send("Check everything")}>Look for junk</button></div>
    </div>
  );
}

function TrashCard({ onEmptyTrash }: { onEmptyTrash: () => void }) {
  const { health } = useScans();
  const size = health?.trash_size ?? 0;
  return (
    <div className="chat-card">
      <p>{!health ? "The Trash is being measured." : size > 0
        ? `The Trash holds ${fmt(size)}, counting every drive. Emptying it cannot be undone.` : "The Trash is empty."}</p>
      {size > 0 && <div className="chat-actions"><button className="btn" onClick={onEmptyTrash}>Empty the Trash…</button></div>}
    </div>
  );
}

function PastCard({ onPage }: { onPage: (p: Page) => void }) {
  const [log, setLog] = useState<RestoreEntry[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => { api.readRestoreLog().then(setLog).catch((e) => setError(String(e))); }, []);
  return (
    <div className="chat-card">
      {error && <Notice kind="bad">The history could not be read: {error}</Notice>}
      {log?.length === 0 && <p>Nothing has been cleaned yet.</p>}
      {log?.slice(0, 3).map((e, i) => <p key={i}>{timeAgo(e.started_at)}: {count(e.operation_count, "item")}, {e.size}</p>)}
      {log && log.length > 0 && <div className="chat-actions"><button className="btn" onClick={() => onPage("history")}>Open History to put things back</button></div>}
    </div>
  );
}

function Repair() {
  const { data, running, errors } = useScans();
  const { say } = useChat();
  const cleaner = useJunkCleaner();
  if (running.has("admin")) return <div className="chat-card"><Progress parts={["admin"]} /></div>;
  if (errors.admin) return <div className="chat-card"><Notice kind="bad">{errors.admin}</Notice></div>;
  return (
    <div className="chat-card">
      <p>These need an administrator. macOS asks for the password itself; I never see it.</p>
      {(data.admin ?? []).map((t) => {
        const empty = t.kind === "clean" && t.items.length === 0;
        const start = (dry: boolean) => cleaner.start([{
          id: `admin:${t.id}`, ref: t.id, how: "admin", name: t.name, path: t.desc, size: t.size,
          sizeKnown: t.size > 0, safety: "review", caution: t.caution ?? undefined,
        }], dry, { title: `${t.name}?`, onReport: (r) => say({ text: reportText(r) }) });
        return (
          <div key={t.id} className="chat-task">
            <div>
              <strong>{t.name}</strong>{t.size > 0 && <span className="dim"> {fmt(t.size)}</span>}
              <p className="dim">{empty ? "Nothing to remove." : t.desc}</p>
              {t.caution && !empty && <span className="row-why">{t.caution}</span>}
            </div>
            {!empty && (
              <div className="chat-actions">
                <button className="btn small" disabled={cleaner.busy} onClick={() => start(true)}>Preview</button>
                <button className="btn small" disabled={cleaner.busy} onClick={() => start(false)}>Run…</button>
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}

// ── Page ─────────────────────────────────────────────────────────────────────

export function AssistantPage({ onPage, onEmptyTrash }: { onPage: (p: Page) => void; onEmptyTrash: () => void }) {
  const { messages, thinking, send } = useChat();
  const { spared, setSpared } = useScans();
  const { busy } = useJunkCleaner();
  const [text, setText] = useState("");
  const [askAi, setAskAi] = useState(false);
  const end = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const last = messages[messages.length - 1]?.id;

  useEffect(() => { input.current?.focus(); loadSettings().then((s) => setAskAi(s.assistant_uses_ai && s.ai_mode !== "off")); }, []);
  useEffect(() => { end.current?.scrollIntoView({ block: "end" }); }, [last, thinking, busy]);

  const submit = (t: string) => { send(t); setText(""); };
  const pills = (list: string[]) => (
    <div className="pills">{list.map((r) => <button key={r} className="pill" disabled={thinking} onClick={() => submit(r)}>{r}</button>)}</div>
  );

  return (
    <>
      <div className="chat" role="log" aria-live="polite">
        {messages.length === 0 && <><PageHead title="What should I clean up?" sub={HELP} />{pills(START)}</>}
        {messages.map((m) => (
          <div key={m.id} className={`chat-msg${m.from === "you" ? " you" : ""}${m.card && m.card.type !== "open" ? " wide" : ""}`}>
            {m.text && <div className="chat-bubble">{m.text}</div>}
            {m.card?.type === "found" && <Found query={m.card.query} />}
            {m.card?.type === "decide" && <Decide id={m.id} card={m.card} />}
            {m.card?.type === "space" && <Space />}
            {m.card?.type === "trash" && <TrashCard onEmptyTrash={onEmptyTrash} />}
            {m.card?.type === "history" && <PastCard onPage={onPage} />}
            {m.card?.type === "repair" && <Repair />}
            {m.card?.type === "open" && (() => {
              const { page, label } = m.card;
              return <div className="chat-actions"><button className="btn" onClick={() => onPage(page)}>{label}</button></div>;
            })()}
            {m.replies && m.id === last && pills(m.replies)}
          </div>
        ))}
        {thinking && <div className="chat-msg"><div className="step on"><Spinner />Asking the AI what you mean</div></div>}
        {busy && <div className="chat-msg"><div className="step on"><Spinner />Working. Big folders are measured again first, so this can take a minute.</div></div>}
        <div ref={end} />
      </div>

      <form className="composer" onSubmit={(e) => { e.preventDefault(); submit(text); }}>
        {spared.length > 0 && (
          <div className="pills"><span className="dim">Leaving alone</span>
            {spared.map((x) => (
              <button key={x.id} type="button" className="pill" title={`Stop leaving ${x.label} alone`}
                onClick={() => setSpared(spared.filter((y) => y.id !== x.id))}>{x.label}<Icon name="x" size={12} /></button>
            ))}
          </div>
        )}
        <div className="ask">
          <input ref={input} value={text} maxLength={500} aria-label="Message"
            placeholder="For example: free up 20 GB, but leave Docker alone" onChange={(e) => setText(e.target.value)} />
          <button className="btn primary" type="submit" disabled={!text.trim() || thinking}>Send</button>
        </div>
        <p>{askAi
          ? "Understood on this Mac. Only a message it cannot place goes to your AI, without paths or results."
          : "Understood on this Mac. Nothing you type leaves it."}</p>
      </form>
    </>
  );
}
