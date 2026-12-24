/// Duplicates finder — groups of identical files; the user picks which copies go.
///
/// Invariant enforced here AND re-verified by the backend: at least one copy
/// of every group always stays.

import { useMemo, useState } from "react";
import { api } from "../lib/api";
import type { DupArea, DupCopy, DupRemoval, DuplicateGroup, DuplicateScanResult } from "../lib/types";
import { useFinder } from "../lib/finder";
import { count, fmt, shortPath } from "../lib/format";
import { RootPicker } from "./RootPicker";
import { trashedIds, useCleaner } from "./Dialogs";
import type { ConfirmItem } from "./Dialogs";
import { ScanProgress } from "./ScanProgress";
import { Icon } from "./Icon";
import { FileTools } from "./LargeFilesPage";
import { ActionBar, Check, CleanPair, Empty, Notice, PageHead, Tag } from "./ui";

/** Every copy with its area/lock — tolerant of results that predate `copies`. */
function copiesOf(group: DuplicateGroup): DupCopy[] {
  return group.copies?.length
    ? group.copies
    : group.paths.map(path => ({ path, area: "user" as DupArea }));
}

const AREA_LABEL: Record<DupArea, string> = {
  user: "",
  hidden: "hidden folder",
  library: "app data",
  package: "inside a package",
  cloud: "cloud-synced",
};

/** How many copies of this group are NOT marked for removal. */
function keptCount(group: DuplicateGroup, toDelete: Set<string>): number {
  return group.paths.filter(p => !toDelete.has(p)).length;
}

function Group({ group, toDelete, onToggle }: {
  group: DuplicateGroup; toDelete: Set<string>; onToggle: (group: DuplicateGroup, path: string, on: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  const kept = keptCount(group, toDelete);
  const marked = group.paths.length - kept;
  return (
    <div className="fold">
      <div className="fold-head">
        <button type="button" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          <span className="fold-text"><strong>{group.name}</strong><span>{group.count} copies, {fmt(group.size_each)} each{marked > 0 ? `, ${marked} to remove` : ""}</span></span>
          <span className="fold-size"><strong>{fmt(group.total_waste)}</strong><span>to gain</span></span>
          <Icon name="chevron" size={16} className="turn" />
        </button>
      </div>
      {open && (
        <ul className="rows">
          {copiesOf(group).map((copy) => {
            const isMarked = toDelete.has(copy.path);
            // The last remaining copy can never be ticked, whichever it is.
            const last = !isMarked && kept === 1;
            return (
              <li key={copy.path} className={`row${copy.locked ? " off" : ""}`}>
                <Check on={isMarked} disabled={last || !!copy.locked} label={`Remove ${copy.path}`} onChange={(on) => onToggle(group, copy.path, on)} />
                <div className="row-main">
                  <div className="row-name">{copy.path.split("/").pop()}
                    {copy.area !== "user" && <Tag tone={copy.locked ? undefined : "warn"}>{AREA_LABEL[copy.area]}</Tag>}
                    {!isMarked && <Tag tone="good">stays</Tag>}
                  </div>
                  <div className="row-path" title={copy.path}>{shortPath(copy.path)}</div>
                  {(copy.locked || copy.caution) && <div className="row-why">{copy.locked || copy.caution}</div>}
                </div>
                <FileTools path={copy.path} />
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

// ── Main page ──────────────────────────────────────────────────────────────

export function DuplicatesPage() {
  const [toDelete, setToDelete] = useState<Set<string>>(new Set());
  const f = useFinder<DuplicateScanResult>("duplicates", (root) => { setToDelete(new Set()); return api.scanDuplicates(root); });
  const { state, result, setResult } = f;

  // After a live run: drop the copies that really went, and any group that
  // no longer has a duplicate. No full rescan needed.
  const cleaner = useCleaner(report => {
    const gone = trashedIds(report);
    if (gone.size === 0) return;
    setResult(prev => {
      if (!prev) return prev;
      const groups = prev.groups
        .map(g => {
          const copies = copiesOf(g).filter(c => !gone.has(c.path));
          const removable = copies.filter(c => !c.locked).length;
          return {
            ...g, copies, paths: copies.map(c => c.path), count: copies.length,
            // one copy always stays, and locked copies cannot go at all
            total_waste: g.size_each * Math.min(removable, Math.max(copies.length - 1, 0)),
          };
        })
        // a group needs two copies and something that can still be removed
        .filter(g => g.copies.length >= 2 && g.copies.some(c => !c.locked));
      return { ...prev, groups, total_waste: groups.reduce((s, g) => s + g.total_waste, 0) };
    });
    setToDelete(prev => new Set([...prev].filter(p => !gone.has(p))));
  });

  /**
   * Tick the spare copies among YOUR OWN files only: the first ordinary copy
   * of each group stays, the other ordinary copies are marked. Copies in app
   * data, hidden folders or packages are never ticked here — and a copy of
   * yours is never ticked just because another one exists inside an app.
   */
  function selectAll() {
    if (!result) return;
    const next = new Set<string>();
    for (const g of result.groups) {
      const own = copiesOf(g).filter(c => c.area === "user" && !c.locked);
      own.slice(1).forEach(c => next.add(c.path));
    }
    setToDelete(next);
  }

  function togglePath(group: DuplicateGroup, path: string, checked: boolean) {
    setToDelete(prev => {
      // A locked copy can never be marked, whatever the checkbox says.
      if (checked && copiesOf(group).some(c => c.path === path && c.locked)) return prev;
      // Refuse the tick that would leave no copy of this file.
      if (checked && !prev.has(path) && keptCount(group, prev) <= 1) return prev;
      const n = new Set(prev);
      checked ? n.add(path) : n.delete(path);
      return n;
    });
  }

  /** The request as the backend needs it, plus the list shown for confirmation. */
  const plan = useMemo(() => {
    const groups: DupRemoval[] = [];
    const items: ConfirmItem[] = [];
    for (const g of result?.groups ?? []) {
      const copies = copiesOf(g);
      const removeCopies = copies.filter(c => toDelete.has(c.path) && !c.locked);
      const remove = removeCopies.map(c => c.path);
      const keep = copies.filter(c => !toDelete.has(c.path)).map(c => c.path);
      // Belt and braces: a group with nothing kept is never sent.
      if (remove.length === 0 || keep.length === 0) continue;
      groups.push({ keep, remove });
      removeCopies.forEach(c => items.push({ id: c.path, path: c.path, size: g.size_each, caution: c.caution }));
    }
    return { groups, items, bytes: items.reduce((s, i) => s + i.size, 0) };
  }, [result, toDelete]);

  const clean = (dryRun: boolean) => cleaner.start(plan.items, dryRun, {
    title: "Remove duplicate copies?",
    runner: (dry) => api.removeDuplicates(plan.groups, dry),
    intro: (
      <><strong>{count(plan.items.length, "copy", "copies")}</strong> ({fmt(plan.bytes)}) will move to the Trash. One copy of each
        file stays, and each is compared with it byte for byte right before it goes. What changed since the search is left alone.</>
    ),
  });

  return (
    <>
      <PageHead title="Duplicates" sub="Files that are identical, byte for byte. One copy always stays.">
        <button className="btn primary" disabled={state === "scanning"} onClick={() => void f.scan()}>{result ? "Search again" : "Search"}</button>
      </PageHead>
      <RootPicker value={f.root} onChange={f.setRoot} onScan={(r) => void f.scan(r)} scanning={state === "scanning"} />

      {state === "scanning" && <ScanProgress kind="duplicates" title="Comparing files" hint="A full home folder can take several minutes." />}
      {state === "error" && <Notice kind="bad" action={<button className="link" onClick={() => void f.scan()}>Try again</button>}>{f.error}</Notice>}
      {state === "idle" && (
        <Empty icon="copies" title="Where should it look?">
          Choose a drive above, or type a folder. Copies inside apps and packages are shown but stay. Files over 200 MB are skipped.
        </Empty>
      )}

      {state === "done" && result && (
        <>
          {result.protected_only_groups > 0 && (
            <Notice>{count(result.protected_only_groups, "more group")} of identical files are only inside apps, packages or cloud folders. Those need every copy, so they are not listed.</Notice>
          )}
          {result.groups.length === 0 ? <Empty icon="check" title="No duplicates found">Files between 8 KB and 200 MB in {shortPath(result.root)} were compared.</Empty> : (
            <>
              <div className="toolbar">
                <strong>{fmt(result.total_waste)} in {count(result.groups.length, "group")}</strong>
                <span className="dim">{result.files_scanned.toLocaleString()} files compared</span><span className="grow" />
                <button className="btn" onClick={selectAll}>Tick my spare copies</button>
                <button className="btn" disabled={toDelete.size === 0} onClick={() => setToDelete(new Set())}>Untick all</button>
              </div>
              <div className="folds">{result.groups.map((g) => <Group key={g.hash} group={g} toDelete={toDelete} onToggle={togglePath} />)}</div>
              <ActionBar count={`${count(plan.items.length, "copy", "copies")} ticked`} note="They go to the Trash.">
                <CleanPair verb="Move to Trash" bytes={plan.bytes} disabled={plan.items.length === 0} busy={cleaner.busy} onRun={clean} />
              </ActionBar>
            </>
          )}
        </>
      )}
      {cleaner.dialogs}
    </>
  );
}
