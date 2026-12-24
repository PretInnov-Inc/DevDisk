/// History — what was removed, when, and the way back.

import { useEffect, useState } from "react";
import type { Toast } from "../App";
import { api } from "../lib/api";
import { count, fmt, shortPath } from "../lib/format";
import type { RestoreEntry } from "../lib/types";
import { Icon } from "./Icon";
import { Empty, Loading, Notice, PageHead, Spinner, Tag } from "./ui";

export function HistoryPage({ onSay }: { onSay: (text: string, kind?: Toast["kind"]) => void }) {
  const [entries, setEntries] = useState<RestoreEntry[] | null>(null);
  const [error, setError] = useState("");
  const load = () => api.readRestoreLog().then(setEntries).catch((e) => setError(String(e)));
  useEffect(() => { void load(); }, []);

  return (
    <>
      <PageHead title="History" sub="Everything DevDisk removed. What is still in the Trash can go back to where it was." />
      {error && <Notice kind="bad">{error}</Notice>}
      {!entries && !error && <Loading>Reading the history</Loading>}
      {entries?.length === 0 && <Empty icon="clock" title="Nothing has been removed yet">Each clean is written down here with every item in it.</Empty>}
      {entries && entries.length > 0 && <div className="folds">{entries.map((e, i) => <Entry key={`${e.started_at}${i}`} e={e} onSay={onSay} onChanged={() => void load()} />)}</div>}
    </>
  );
}

function Entry({ e, onSay, onChanged }: { e: RestoreEntry; onSay: (text: string, kind?: Toast["kind"]) => void; onChanged: () => void }) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState("");
  const when = new Date(e.started_at);
  const back = e.paths.filter((p) => p.restorable);

  async function putBack(paths: string[]) {
    let done = 0;
    let problem = "";
    for (const p of paths) {
      setBusy(p);
      try { await api.putBack(e.started_at, p); done++; } catch (err) { problem = String(err); }
    }
    setBusy("");
    if (problem) onSay(`${done > 0 ? `${count(done, "item")} put back. ` : ""}Not everything could go back: ${problem}`, "bad");
    else onSay(`${count(done, "item")} put back.`);
    onChanged();
  }

  const facts = [
    e.actions.trashed > 0 && `${e.actions.trashed} to the Trash`, e.actions.removed > 0 && `${e.actions.removed} erased`,
    e.actions.skipped > 0 && `${e.actions.skipped} skipped`,
  ].filter(Boolean).join(", ");
  return (
    <div className="fold">
      <div className="fold-head">
        <button type="button" aria-expanded={open} disabled={e.paths.length === 0} onClick={() => setOpen((o) => !o)}>
          <span className="fold-text"><strong>{Number.isNaN(when.getTime()) ? e.started_at : when.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}</strong>
            <span>{e.source === "mole" ? `mole ${e.command}` : e.command}{facts && `: ${facts}`}</span></span>
          {e.actions.failed > 0 && <Tag tone="bad">{e.actions.failed} not removed</Tag>}
          <span className="fold-size"><strong>{e.size}</strong></span>
          <Icon name="chevron" size={16} className="turn" />
        </button>
        {back.length > 0 && <button className="btn small" style={{ flex: "none", padding: "2px 11px", margin: "0 14px 0 0" }} disabled={!!busy} onClick={() => void putBack(back.map((p) => p.path))}>
          {busy ? <Spinner size={13} /> : <Icon name="undo" size={14} />}Put back {back.length > 1 ? `all ${back.length}` : ""}</button>}
      </div>
      {open && (
        <ul className="rows">
          {e.paths.map((p) => (
            <li key={p.path} className="row">
              <div className="row-main"><div className="row-path" title={p.path}>{shortPath(p.path)}</div></div>
              {p.size > 0 && <span className="row-size">{fmt(p.size)}</span>}
              {p.restorable
                ? <button className="btn small" disabled={!!busy} onClick={() => void putBack([p.path])}>{busy === p.path ? <Spinner size={13} /> : "Put back"}</button>
                : <span className="row-date">{p.trash ? "no longer in the Trash" : "cannot go back"}</span>}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
