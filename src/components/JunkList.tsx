/// The list of things that can be cleaned: collapsible sections with one row
/// per item. Used by both cleaning pages and inside the Assistant.

import { createContext, useContext, useRef, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../lib/api";
import { count, fmt, shortPath } from "../lib/format";
import { allItems, bytes, explain, HUE, runJunk, sizeLabel } from "../lib/junk";
import type { JunkItem, JunkSection } from "../lib/junk";
import { useScans } from "../lib/scans";
import type { ExecReport } from "../lib/types";
import { useCleaner } from "./Dialogs";
import { Icon } from "./Icon";
import { ActionBar, Check, CleanPair, Tag } from "./ui";

function Row({ item }: { item: JunkItem }) {
  const { isTicked, tick } = useScans();
  const [open, setOpen] = useState(false);
  const why = item.inUse ?? item.caution;
  return (
    <li className={`row${item.safety === "keep" ? " off" : ""}`}>
      <Check on={isTicked(item)} disabled={item.safety === "keep"} label={item.name} onChange={(on) => tick([item], on)} />
      <div className="row-main">
        <div className="row-name">{item.name}
          {item.inUse ? <Tag tone="info">in use</Tag>
            : item.safety === "keep" ? <Tag>keep</Tag>
            : item.safety === "review" ? <Tag tone="warn">your decision</Tag> : null}
          {item.verdict?.suggested && item.safety !== "safe" && <Tag title="The model would remove this. DevDisk leaves the decision to you.">AI suggests</Tag>}
        </div>
        <div className="row-path" title={item.path}>{item.how === "tool" ? `Runs ${item.path}` : shortPath(item.path)}</div>
        {why ? <div className="row-why">{why}</div> : item.note ? <div className="row-note">{shortPath(item.note)}</div> : null}
        {open && (
          <div className="row-more">
            {explain(item)}
            {item.verdict && <> The model calls it “{item.verdict.category}” and is {Math.round(item.verdict.confidence * 100)}% sure.
              {item.verdict.regen && item.verdict.regen !== "n/a" && ` It comes back by: ${item.verdict.regen}.`}</>}
          </div>
        )}
      </div>
      {item.date && <span className="row-date">{item.date}</span>}
      <span className="row-size">{sizeLabel(item)}</span>
      <span className="row-tools">
        <button type="button" className="tool" aria-expanded={open} title="Why?" aria-label={`Why ${item.name} is listed this way`} onClick={() => setOpen((o) => !o)}><Icon name="info" size={16} /></button>
        <button type="button" className="tool" disabled={item.how !== "trash"} title="Show in Finder" aria-label={`Show ${item.name} in Finder`}
          onClick={() => { api.openInFinder(item.path).catch(() => {}); }}><Icon name="finder" size={16} /></button>
      </span>
    </li>
  );
}

function Section({ section }: { section: JunkSection }) {
  const { isTicked, tick } = useScans();
  const [open, setOpen] = useState(false);
  const can = section.items.filter((i) => i.safety !== "keep");
  const on = section.items.filter(isTicked);
  return (
    <div className="fold">
      <div className="fold-head">
        <Check label={`Select all in ${section.label}`} disabled={can.length === 0}
          on={on.length > 0 && on.length === can.length} some={on.length > 0}
          // Ticking the whole section never sweeps in what is in use.
          onChange={(v) => tick(v ? can.filter((i) => !i.inUse) : can, v)} />
        <button type="button" onClick={() => setOpen((o) => !o)} aria-expanded={open}>
          <span className="fold-icon" style={{ color: HUE[section.group] }}><Icon name={section.icon} size={19} /></span>
          <span className="fold-text"><strong>{section.label}</strong><span>{section.desc}</span></span>
          <span className="fold-size"><strong>{fmt(bytes(section.items))}</strong><span>{on.length > 0 ? `${on.length} of ${section.items.length} ticked` : count(section.items.length, "item")}</span></span>
          <Icon name="chevron" size={16} className="turn" />
        </button>
      </div>
      {open && <ul className="rows">{section.items.map((i) => <Row key={i.id} item={i} />)}</ul>}
    </div>
  );
}

export function JunkSections({ sections, grouped = true }: { sections: JunkSection[]; grouped?: boolean }) {
  if (!grouped) return <div className="folds">{sections.map((s) => <Section key={s.id} section={s} />)}</div>;
  return (
    <>
      {[...new Set(sections.map((s) => s.group))].map((g) => (
        <section key={g} className="group">
          <h2><i style={{ background: HUE[g] }} />{g}</h2>
          <div className="folds">{sections.filter((s) => s.group === g).map((s) => <Section key={s.id} section={s} />)}</div>
        </section>
      ))}
    </>
  );
}

interface CleanOptions {
  title?: string;
  onReport?: (r: ExecReport) => void;
}
interface JunkCleaner {
  start: (picked: JunkItem[], dryRun: boolean, opts?: CleanOptions) => void;
  busy: boolean;
}
const CleanerContext = createContext<JunkCleaner | null>(null);

export function useJunkCleaner(): JunkCleaner {
  const v = useContext(CleanerContext);
  if (!v) throw new Error("useJunkCleaner outside JunkCleanerProvider");
  return v;
}

/**
 * The one place junk is previewed or cleaned: list, confirm, run, truthful
 * result. It sits above the pages, so a clean that is still running when the
 * user goes elsewhere reports back all the same, and two never overlap.
 */
export function JunkCleanerProvider({ children }: { children: ReactNode }) {
  const { afterClean } = useScans();
  const job = useRef<{ items: JunkItem[]; onReport?: CleanOptions["onReport"] }>({ items: [] });
  const cleaner = useCleaner((report) => {
    afterClean(report, job.current.items);
    job.current.onReport?.(report);
  });

  function start(picked: JunkItem[], dryRun: boolean, opts?: CleanOptions) {
    job.current = { items: picked, onReport: opts?.onReport };
    const trash = picked.filter((i) => i.how === "trash");
    const tools = picked.filter((i) => i.how === "tool");
    const admin = picked.filter((i) => i.how === "admin");
    const n = (list: JunkItem[]) => count(list.length, "item");
    cleaner.start(
      picked.map((i) => ({
        id: i.id, path: i.path, size: i.size, label: i.how === "trash" ? undefined : i.name,
        caution: i.inUse ? `${i.inUse}. Quit it first, or this will be skipped.` : i.caution,
      })),
      dryRun,
      {
        runner: (dry) => runJunk(picked, dry),
        title: opts?.title ?? `Clean ${n(picked)}?`,
        confirmLabel: tools.length + admin.length > 0 ? "Clean" : "Move to Trash",
        canEmptyTrash: trash.length > 0,
        intro: (
          <>
            {trash.length > 0 && <div><strong>{n(trash)}</strong> ({fmt(bytes(trash))}) will move to the Trash. Put them back from History until it is emptied.</div>}
            {tools.length > 0 && <div><strong>{n(tools)}</strong> ({fmt(bytes(tools))}) will be cleaned by the tool's own command. That cannot be undone, but the tool downloads what it needs again.</div>}
            {admin.length > 0 && <div><strong>{n(admin)}</strong> ({fmt(bytes(admin))}) will be deleted for good. macOS will ask for an administrator password.</div>}
          </>
        ),
      },
    );
  }
  return (
    <CleanerContext.Provider value={{ start, busy: cleaner.busy }}>
      {children}
      {cleaner.dialogs}
    </CleanerContext.Provider>
  );
}

export function JunkActionBar({ sections }: { sections: JunkSection[] }) {
  const { isTicked } = useScans();
  const cleaner = useJunkCleaner();
  const picked = allItems(sections).filter(isTicked);
  return (
    <ActionBar count={`${count(picked.length, "item")} ticked`} note="You see the full list before anything goes.">
      <CleanPair verb="Clean" bytes={bytes(picked)} disabled={picked.length === 0} busy={cleaner.busy} onRun={(dry) => cleaner.start(picked, dry)} />
    </ActionBar>
  );
}
