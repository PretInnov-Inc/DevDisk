/// Shared confirm + result dialogs and the `useCleaner` flow every page uses
/// to move things to the Trash.
///
/// Two rules live here so no page can get them wrong:
///   1. Before anything is removed the user sees the exact list of paths.
///   2. Afterwards the UI reports what the backend says happened to each
///      item — never what was requested.

import { useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../lib/api";
import type { ExecReport, ItemResult } from "../lib/types";
import { count, fmt, shortPath } from "../lib/format";
import { wantsEmptyTrash } from "../lib/settings";
import { Icon } from "./Icon";
import { Notice } from "./ui";

export interface ConfirmItem {
  id: string;
  path: string;
  size: number;
  /** Shown instead of the bare path when present. */
  label?: string;
  /** Why removing this is not freely reversible. */
  caution?: string;
}

// ── Modal shell ──────────────────────────────────────────────────────────────

export function Modal({ title, onEscape, children, actions, wide }: {
  title: string; onEscape: () => void; children: ReactNode; actions: ReactNode; wide?: boolean;
}) {
  const box = useRef<HTMLDialogElement>(null);
  // A real modal dialog: the page behind it cannot be reached with Tab.
  useEffect(() => {
    const el = box.current;
    const before = document.activeElement as HTMLElement | null;
    el?.showModal();
    // Focus starts on the first button, which is always the harmless one.
    el?.querySelector<HTMLElement>(".dialog-actions button")?.focus();
    return () => { el?.close(); before?.focus?.(); };
  }, []);
  return (
    <dialog ref={box} className={`dialog${wide ? " wide" : ""}`} aria-label={title} onCancel={(e) => { e.preventDefault(); onEscape(); }}>
      <h2>{title}</h2>
      <div className="dialog-body">{children}</div>
      <div className="dialog-actions">{actions}</div>
    </dialog>
  );
}

// ── Confirm ──────────────────────────────────────────────────────────────────

export function ConfirmDialog({
  title, intro, items, confirmLabel, offerEmptyTrash, onConfirm, onCancel,
}: {
  title: string;
  intro?: ReactNode;
  items: ConfirmItem[];
  confirmLabel: string;
  /** Show the "then empty the Trash" option (pre-ticked from Settings). */
  offerEmptyTrash?: boolean;
  onConfirm: (emptyTrash: boolean) => void;
  onCancel: () => void;
}) {
  const sorted = useMemo(() => [...items].sort((a, b) => b.size - a.size), [items]);
  const cautioned = sorted.filter(i => i.caution);
  const total = sorted.reduce((s, i) => s + i.size, 0);
  const [ack, setAck] = useState(false);
  const [emptyTrash, setEmptyTrash] = useState(!!offerEmptyTrash && wantsEmptyTrash());
  const blocked = cautioned.length > 0 && !ack;
  return (
    <Modal title={title} onEscape={onCancel} wide actions={
      <>
        <button className="btn" onClick={onCancel}>Cancel</button>
        <button className="btn danger" disabled={blocked} onClick={() => onConfirm(emptyTrash)}>{confirmLabel}</button>
      </>
    }>
      <div className="dialog-intro">
        {intro ?? <><strong>{count(sorted.length, "item")}</strong> ({fmt(total)}) will move to the Trash. Put them back from History until the Trash is emptied.</>}
      </div>
      <ul className="list" tabIndex={0} aria-label="Items that will be removed">
        {sorted.map((i) => (
          <li key={i.id} className={i.caution ? "caution" : ""}>
            <div>
              {i.label && <strong>{i.label}</strong>}
              <span className="row-path" title={i.path}>{shortPath(i.path)}</span>
              {i.caution && <span className="row-why">{i.caution}</span>}
            </div>
            <span className="row-size">{i.size > 0 ? fmt(i.size) : ""}</span>
          </li>
        ))}
      </ul>
      {cautioned.length > 0 && (
        <label className="tickline">
          <input type="checkbox" className="check" checked={ack} onChange={(e) => setAck(e.target.checked)} />
          <span>I checked the {cautioned.length === 1 ? "item" : `${cautioned.length} items`} with a warning. {cautioned.length === 1 ? "It" : "They"} can go.</span>
        </label>
      )}
      {offerEmptyTrash && (
        <label className="tickline">
          <input type="checkbox" className="check" checked={emptyTrash} onChange={(e) => setEmptyTrash(e.target.checked)} />
          <span>Then empty the Trash.{emptyTrash && <strong className="bad-text"> This erases everything in it for good, also what was there before.</strong>}</span>
        </label>
      )}
    </Modal>
  );
}

/// A plain yes/no confirmation for actions that are not a list of paths.
export function SimpleConfirm({
  title, children, confirmLabel, danger = true, onConfirm, onCancel,
}: {
  title: string;
  children: ReactNode;
  confirmLabel: string;
  danger?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  return (
    <Modal title={title} onEscape={onCancel} actions={
      <>
        <button className="btn" onClick={onCancel}>Cancel</button>
        <button className={`btn ${danger ? "danger" : "primary"}`} onClick={onConfirm}>{confirmLabel}</button>
      </>
    }>{children}</Modal>
  );
}

// ── Result ───────────────────────────────────────────────────────────────────

const STATUS_LABEL: Record<string, string> = {
  trashed: "Moved to Trash",
  would_trash: "Would be moved to Trash",
  deleted: "Permanently deleted",
  would_delete: "Would be permanently deleted",
  blocked: "Protected, not removed",
  failed: "Could not be removed",
  missing: "Already gone",
  covered: "Included with its folder",
  done: "Done",
  would_run: "Would run",
};

function ResultGroup({ status, rows, open }: { status: string; rows: ItemResult[]; open: boolean }) {
  const [expanded, setExpanded] = useState(open);
  if (rows.length === 0) return null;
  return (
    <div className={`result ${status}`}>
      <button onClick={() => setExpanded((e) => !e)} aria-expanded={expanded}>
        <i /><span>{STATUS_LABEL[status] ?? status}</span><span>{rows.length}</span><Icon name="chevron" size={14} className="turn" />
      </button>
      {expanded && (
        <ul>
          {rows.map((r, i) => (
            <li key={`${r.id}-${i}`}>
              <span className="row-path" title={r.path}>{shortPath(r.path)}</span>
              {!["would_trash", "deleted", "would_delete"].includes(status) && (status !== "trashed" || r.message.includes("instead")) && r.message && (
                <span className="row-why">{r.message}</span>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function ResultDialog({
  report, error, trashNote, onClose,
}: {
  report: ExecReport | null;
  error?: string;
  /** Outcome of the optional "then empty the Trash" step. */
  trashNote?: string;
  onClose: () => void;
}) {
  const by = (status: string) => (report?.results ?? []).filter(r => r.status === status);
  const preview = report?.dry_run ?? false;
  const problems = (report?.failed ?? 0) > 0;
  const title = error
    ? "Something went wrong"
    : preview
    ? "Preview: nothing was changed"
    : problems
    ? (report!.trashed + report!.removed > 0 ? "Finished with problems" : "Nothing was removed")
    : "Done";
  const few = (report?.results.length ?? 0) <= 12;
  const stat = (n: ReactNode, text: string, tone = "") => <div className={`stat ${tone}`}><strong>{n}</strong><span>{text}</span></div>;
  return (
    <Modal title={title} onEscape={onClose} wide actions={<button className="btn primary" onClick={onClose}>Close</button>}>
      {report && (
        <>
          <div className="stats">
            {stat(fmt(report.freed_bytes), preview ? "would be freed" : report.trashed > 0 ? "free once the Trash is emptied" : "freed")}
            {(report.trashed > 0 || report.removed === 0) && stat(report.trashed, preview ? "would go to the Trash" : "moved to the Trash")}
            {report.removed > 0 && stat(report.removed, preview ? "would be erased" : "erased for good")}
            {report.failed > 0 && stat(report.failed, "not removed", "bad")}
            {report.skipped > 0 && stat(report.skipped, "skipped")}
          </div>
          {report.warnings.map((w, i) => <Notice key={i} kind="warn">{w}</Notice>)}
          <div className="results">
            <ResultGroup status="failed" rows={by("failed")} open />
            <ResultGroup status="blocked" rows={by("blocked")} open />
            <ResultGroup status={preview ? "would_delete" : "deleted"} rows={by(preview ? "would_delete" : "deleted")} open={few} />
            <ResultGroup status={preview ? "would_trash" : "trashed"} rows={by(preview ? "would_trash" : "trashed")} open={few} />
            <ResultGroup status={preview ? "would_run" : "done"} rows={by(preview ? "would_run" : "done")} open />
            <ResultGroup status="covered" rows={by("covered")} open={false} />
            <ResultGroup status="missing" rows={by("missing")} open={false} />
          </div>
          {!preview && report.trashed > 0 && !trashNote && <p className="dim">Changed your mind? Open History and choose Put back.</p>}
        </>
      )}
      {trashNote && <p className="dim">{trashNote}</p>}
      {error && <Notice kind="bad">{error}</Notice>}
    </Modal>
  );
}

// ── The flow ─────────────────────────────────────────────────────────────────

type Runner = (dryRun: boolean) => Promise<ExecReport>;

interface Pending {
  items: ConfirmItem[];
  runner: Runner;
  title: string;
  intro?: ReactNode;
  confirmLabel?: string;
  canEmptyTrash?: boolean;
}

/**
 * One place for: preview → (confirm with full list) → run → truthful result.
 * `onFinished` fires when the result dialog is closed, with the report, so the
 * page can drop exactly the items that were really moved.
 */
export function useCleaner(onFinished?: (report: ExecReport) => void) {
  const [pending, setPending] = useState<Pending | null>(null);
  const [busy, setBusy] = useState(false);
  const [report, setReport] = useState<ExecReport | null>(null);
  const [error, setError] = useState("");
  const [trashNote, setTrashNote] = useState("");
  const [showResult, setShowResult] = useState(false);
  const running = useRef(false);

  async function run(runner: Runner, dryRun: boolean, emptyTrash: boolean) {
    if (running.current) return; // a double click must not start two runs
    running.current = true;
    setPending(null); setBusy(true); setReport(null); setError(""); setTrashNote("");
    try {
      const r = await runner(dryRun);
      setReport(r);
      if (!dryRun && emptyTrash && r.trashed > 0) {
        try {
          const freed = await api.emptyTrash();
          setTrashNote(`The Trash was emptied: ${fmt(freed)} erased for good.`);
        } catch (e) {
          setTrashNote(`The Trash was not emptied: ${e}`);
        }
      }
    } catch (e) {
      setError(String(e));
    } finally {
      running.current = false;
      setBusy(false);
      setShowResult(true);
    }
  }

  /** Default runner: move plain paths to the Trash. */
  const cleanRunner = (items: ConfirmItem[]): Runner => (dryRun) =>
    api.execute(items.map(i => ({ id: i.id, path: i.path, action_type: "clean" as const, size: i.size })), dryRun);

  /**
   * Start a clean. A preview runs straight away (it changes nothing); a live
   * run always goes through the confirmation that lists every path.
   */
  function start(items: ConfirmItem[], dryRun: boolean, opts?: Partial<Omit<Pending, "items">>) {
    if (items.length === 0 || busy) return;
    const runner = opts?.runner ?? cleanRunner(items);
    if (dryRun) { void run(runner, true, false); return; }
    setPending({ items, runner, title: opts?.title ?? "Move to Trash?", intro: opts?.intro,
      confirmLabel: opts?.confirmLabel, canEmptyTrash: opts?.canEmptyTrash });
  }

  const dialogs = (
    <>
      {pending && (
        <ConfirmDialog
          title={pending.title}
          intro={pending.intro}
          items={pending.items}
          confirmLabel={pending.confirmLabel ?? "Move to Trash"}
          offerEmptyTrash={pending.canEmptyTrash ?? true}
          onCancel={() => setPending(null)}
          onConfirm={(emptyTrash) => void run(pending.runner, false, emptyTrash)}
        />
      )}
      {showResult && (
        <ResultDialog
          report={report}
          error={error}
          trashNote={trashNote}
          onClose={() => {
            setShowResult(false);
            if (report) onFinished?.(report);
          }}
        />
      )}
    </>
  );

  return { start, busy, dialogs };
}

/** Ids of the items a live report says really went to the Trash. */
export function trashedIds(report: ExecReport): Set<string> {
  if (report.dry_run) return new Set();
  return new Set(report.results.filter(r => r.status === "trashed" || r.status === "deleted").map(r => r.id));
}
