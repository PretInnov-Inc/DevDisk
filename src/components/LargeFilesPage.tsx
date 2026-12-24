/// Large files — the biggest and the longest unused files in a folder.

import { useMemo, useState } from "react";
import { api } from "../lib/api";
import { useFinder } from "../lib/finder";
import { count, fmt, shortPath } from "../lib/format";
import type { LargeFileEntry, LargeFilesScanResult } from "../lib/types";
import { trashedIds, useCleaner } from "./Dialogs";
import { Icon, TYPE_ICON } from "./Icon";
import { RootPicker } from "./RootPicker";
import { ScanProgress } from "./ScanProgress";
import { ActionBar, Check, CleanPair, Empty, Notice, PageHead, SearchField, Segments } from "./ui";

const TYPE_NAME: Record<string, string> = {
  video: "Videos", image: "Images", archive: "Archives", document: "Documents", app: "Apps", vm: "Virtual machines", other: "Other",
};
const SIZES = [50, 100, 250, 500, 1000];

export function LargeFilesPage() {
  const [minMb, setMinMb] = useState(100);
  const [sort, setSort] = useState<"size" | "old" | "name">("size");
  const [type, setType] = useState("all");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [query, setQuery] = useState("");
  const f = useFinder<LargeFilesScanResult>("large-files", (root) => { setSelected(new Set()); setType("all"); return api.scanLargeFiles(root, minMb); }, (s) => setMinMb(s.large_file_min_mb));
  const { result, state } = f;

  // Drop exactly the files that really went to the Trash, without a full rescan.
  const cleaner = useCleaner((report) => {
    const gone = trashedIds(report);
    if (gone.size === 0) return;
    f.setResult((prev) => {
      if (!prev) return prev;
      const files = prev.files.filter((x) => !gone.has(x.path));
      return { ...prev, files, total_size: files.reduce((s, x) => s + x.size, 0) };
    });
    setSelected((prev) => new Set([...prev].filter((p) => !gone.has(p))));
  });

  const types = useMemo(() => {
    const map = new Map<string, number>();
    for (const x of result?.files ?? []) map.set(x.file_type, (map.get(x.file_type) ?? 0) + x.size);
    return [...map].sort((a, b) => b[1] - a[1]);
  }, [result]);

  const used = (x: LargeFileEntry) => x.last_accessed ?? x.last_modified ?? "";
  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (result?.files ?? [])
      .filter((x) => (type === "all" || x.file_type === type) && (!q || x.path.toLowerCase().includes(q)))
      .sort((a, b) => sort === "name" ? a.name.localeCompare(b.name) : sort === "old" ? used(a).localeCompare(used(b)) : b.size - a.size)
      .slice(0, 100);
  }, [result, sort, type, query]);

  // From every file found, not just the visible ones: a filter must not
  // quietly change what a clean does.
  const picked = (result?.files ?? []).filter((x) => selected.has(x.path));
  const hidden = picked.length - shown.filter((x) => selected.has(x.path)).length;
  const sizes = SIZES.includes(minMb) ? SIZES : [...SIZES, minMb].sort((a, b) => a - b);

  return (
    <>
      <PageHead title="Large files" sub="Your own files, biggest or longest unused first. Nothing is ticked for you.">
        <label className="set-unit"><span className="dim">From</span>
          <select className="field" value={minMb} disabled={state === "scanning"} onChange={(e) => setMinMb(Number(e.target.value))}>
            {sizes.map((mb) => <option key={mb} value={mb}>{mb >= 1000 ? `${mb / 1000} GB` : `${mb} MB`}</option>)}
          </select></label>
        <button className="btn primary" disabled={state === "scanning"} onClick={() => void f.scan()}>{result ? "Search again" : "Search"}</button>
      </PageHead>
      <RootPicker value={f.root} onChange={f.setRoot} onScan={(r) => void f.scan(r)} scanning={state === "scanning"} />

      {state === "scanning" && <ScanProgress kind="large" title="Looking for large files" hint={f.root === "/" ? "The whole Mac takes a few minutes." : undefined} />}
      {state === "error" && <Notice kind="bad" action={<button className="link" onClick={() => void f.scan()}>Try again</button>}>{f.error}</Notice>}
      {state === "idle" && <Empty icon="file" title="Where should it look?">Choose a drive above, or type a folder and press Search.</Empty>}

      {state === "done" && result && (result.files.length === 0
        ? <Empty icon="check" title={`No file is larger than ${minMb >= 1000 ? `${minMb / 1000} GB` : `${minMb} MB`}`} />
        : (
          <>
            <div className="toolbar">
              <div className="pills" role="group" aria-label="Kind of file">
                <button className="pill" aria-pressed={type === "all"} onClick={() => setType("all")}>All {fmt(result.total_size)}</button>
                {types.map(([t, b]) => (
                  <button key={t} className="pill" aria-pressed={type === t} onClick={() => setType(t)}><Icon name={TYPE_ICON[t] ?? "clip"} size={15} />{TYPE_NAME[t] ?? t} {fmt(b)}</button>
                ))}
              </div>
            </div>
            <div className="toolbar">
              <SearchField value={query} onChange={setQuery} placeholder="Find by name or folder" />
              <Segments label="Order" value={sort} onChange={setSort} options={[["size", "Largest"], ["old", "Unused longest"], ["name", "Name"]]} />
              <span className="grow" /><span className="dim">{shown.length === 100 ? "First 100 shown" : count(shown.length, "file")}</span>
            </div>
            <ul className="panel-list">
              {shown.map((x) => (
                <li key={x.path} className="row">
                  <Check on={selected.has(x.path)} label={x.name} onChange={(on) => setSelected((p) => { const n = new Set(p); if (on) n.add(x.path); else n.delete(x.path); return n; })} />
                  <Icon name={TYPE_ICON[x.file_type] ?? "clip"} className="dim" />
                  <div className="row-main">
                    <div className="row-name">{x.name}</div>
                    <div className="row-path" title={x.path}>{shortPath(x.path)}</div>
                    {x.caution && <div className="row-why">{x.caution}</div>}
                  </div>
                  <span className="row-date">{(sort === "old" ? used(x) : x.last_modified) || ""}</span>
                  <span className="row-size">{fmt(x.size)}</span>
                  <FileTools path={x.path} />
                </li>
              ))}
              {shown.length === 0 && <li className="row dim">No file matches.</li>}
            </ul>
            <ActionBar count={`${count(picked.length, "file")} ticked`} note={hidden > 0 ? `${hidden} of them not shown by the filter` : "They go to the Trash."}>
              <CleanPair verb="Move to Trash" bytes={picked.reduce((s, x) => s + x.size, 0)} disabled={picked.length === 0} busy={cleaner.busy}
                onRun={(dry) => cleaner.start(picked.map((x) => ({ id: x.path, path: x.path, size: x.size, caution: x.caution })), dry)} />
            </ActionBar>
          </>
        ))}
      {cleaner.dialogs}
    </>
  );
}

export function FileTools({ path, look = true }: { path: string; look?: boolean }) {
  return (
    <span className="row-tools">
      {look && <button className="tool" title="Quick Look" aria-label={`Look at ${path}`} onClick={(e) => { e.stopPropagation(); api.quickLook(path).catch(() => {}); }}><Icon name="eye" size={16} /></button>}
      <button className="tool" title="Show in Finder" aria-label={`Show ${path} in Finder`} onClick={(e) => { e.stopPropagation(); api.openInFinder(path).catch(() => {}); }}><Icon name="finder" size={16} /></button>
    </span>
  );
}
