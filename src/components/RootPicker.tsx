/// Where to look: home, the whole Mac, another drive, or a typed path.

import { useScans } from "../lib/scans";
import { Icon } from "./Icon";
import type { IconName } from "./Icon";

export function RootPicker({ value, onChange, onScan, scanning }: {
  value: string; onChange: (root: string) => void; onScan: (root: string) => void; scanning?: boolean;
}) {
  const { stats } = useScans();
  const quick: { icon: IconName; label: string; root: string; note?: string; off?: boolean }[] = [
    { icon: "home", label: "Home", root: "~" },
    { icon: "mac", label: "Whole Mac", root: "/" },
    ...(stats?.volumes ?? []).filter((v) => v.mount !== "/").map((v) => ({
      icon: "drive" as IconName, label: v.name, root: v.mount, note: v.note, off: v.role === "backup" || v.role === "locked",
    })),
  ];
  return (
    <div className="toolbar">
      <div className="pills" role="group" aria-label="Where to look">
        {quick.map((q) => (
          <button key={q.root} type="button" className="pill" aria-pressed={value === q.root} disabled={scanning || q.off} title={q.note || q.root}
            onClick={() => { onChange(q.root); onScan(q.root); }}><Icon name={q.icon} size={15} />{q.label}</button>
        ))}
      </div>
      <input className="field" style={{ flex: 1, minWidth: 150 }} value={value} placeholder="~ or /a/folder" aria-label="Folder to search" spellCheck={false}
        disabled={scanning} onChange={(e) => onChange(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") onScan(value); }} />
    </div>
  );
}
