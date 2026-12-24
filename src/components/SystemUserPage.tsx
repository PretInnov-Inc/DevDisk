/// System & User — everything that is not developer data, on every drive.

import { useEffect } from "react";
import { fmt, timeAgo } from "../lib/format";
import { allItems, bytes, HUE, realPath } from "../lib/junk";
import { SYSTEM_PARTS, useScans } from "../lib/scans";
import { JunkActionBar, JunkSections } from "./JunkList";
import { ScanProgress } from "./ScanProgress";
import { Empty, Notice, PageHead, Vessel } from "./ui";

export function SystemUserPage({ onEmptyTrash }: { onEmptyTrash: () => void }) {
  const { data, running, errors, scannedAt, scan, sections } = useScans();
  const busy = SYSTEM_PARTS.some((p) => running.has(p));
  const have = data.system || data.user || data.drives;
  const drives = data.drives?.drives ?? [];
  const trash = drives.reduce((n, d) => n + d.trash_size, 0);
  const others = drives.map((d) => d.volume.mount).filter((m) => m !== "/");

  // First visit only. Coming back shows what was found before.
  useEffect(() => { if (!have && !busy) void scan(SYSTEM_PARTS); }, []);

  const layers = (mount: string) => [...new Set(sections.system.map((s) => s.group))].map((g) => ({
    label: g, color: HUE[g],
    bytes: bytes(allItems(sections.system.filter((s) => s.group === g)).filter((i) => {
      const other = others.find((m) => realPath(i).startsWith(m + "/")) ?? "/";
      return other === mount;
    })),
  }));

  return (
    <>
      <PageHead title="System & User" sub={have ? (busy ? "Checking again. You can keep reading." : `Caches, logs, downloads and system files on every drive. Checked ${timeAgo(scannedAt.system ?? scannedAt.drives).toLowerCase()}.`) : "Caches, logs, downloads and system files on every drive."}>
        {trash > 0 && <button className="btn" onClick={onEmptyTrash}>Empty the Trash, {fmt(trash)}…</button>}
        <button className="btn" disabled={busy} onClick={() => void scan(SYSTEM_PARTS)}>Check again</button>
      </PageHead>
      {busy && !have && <ScanProgress kind="drives" title="Checking this Mac and every drive" hint="Nothing is changed." />}
      {SYSTEM_PARTS.filter((p) => errors[p]).map((p) => <Notice key={p} kind="warn">Part of the check failed: {errors[p]}</Notice>)}
      {drives.length > 0 && (
        <div className="shelf" style={{ marginBottom: 26 }}>
          {drives.map((d) => <Vessel key={d.volume.mount} volume={d.volume} height={120} layers={layers(d.volume.mount)} />)}
        </div>
      )}
      {drives.filter((d) => d.volume.note && d.volume.role !== "startup" && d.volume.role !== "data").map((d) => (
        <p key={d.volume.mount} className="shelf-note">{d.volume.name} was left alone: {d.volume.note}</p>
      ))}
      <JunkSections sections={sections.system} />
      {have && !busy && sections.system.length === 0 && <Empty icon="check" title="Nothing to clean">No junk was found on the drives DevDisk can reach.</Empty>}
      {sections.system.length > 0 && <JunkActionBar sections={sections.system} />}
    </>
  );
}
