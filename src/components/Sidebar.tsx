/// Navigation.

import { fmt } from "../lib/format";
import { allItems, bytes } from "../lib/junk";
import type { JunkSection } from "../lib/junk";
import { useScans } from "../lib/scans";
import { Icon } from "./Icon";
import type { IconName } from "./Icon";

export type Page =
  | "home" | "assistant" | "system" | "developer" | "large-files" | "duplicates" | "disk-map"
  | "apps" | "updates" | "startup" | "status" | "repairs" | "history" | "settings";

const GROUPS: [Page, IconName, string][][] = [
  [["home", "home", "Home"], ["assistant", "chat", "Assistant"]],
  [["system", "mac", "System & User"], ["developer", "code", "Developer"]],
  [["large-files", "file", "Large files"], ["duplicates", "copies", "Duplicates"], ["disk-map", "map", "Disk map"]],
  [["apps", "apps", "Apps"], ["updates", "up", "Updates"], ["startup", "bolt", "Startup & permissions"], ["status", "pulse", "Status"], ["repairs", "wrench", "Repairs"]],
  [["history", "clock", "History"], ["settings", "gear", "Settings"]],
];

export const PAGES = GROUPS.flat().map(([id]) => id);

export function Sidebar({ page, onPage }: { page: Page; onPage: (p: Page) => void }) {
  const { sections, isTicked } = useScans();
  /** What a clean would free right now, so the number matches the page. */
  const ready = (list: JunkSection[]) => bytes(allItems(list).filter(isTicked));
  const size: Partial<Record<Page, number>> = { system: ready(sections.system), developer: ready(sections.developer) };
  return (
    <nav className="side" aria-label="Pages" data-tauri-drag-region>
      <div className="side-top" data-tauri-drag-region />
      {GROUPS.map((g) => (
        <ul key={g[0][0]}>
          {g.map(([id, icon, label]) => (
            <li key={id}>
              <button type="button" aria-current={page === id ? "page" : undefined} onClick={() => onPage(id)}>
                <Icon name={icon} /><span className="side-label">{label}</span>
                {(size[id] ?? 0) > 0 && <span className="side-size">{fmt(size[id]!)}</span>}
              </button>
            </li>
          ))}
        </ul>
      ))}
    </nav>
  );
}
