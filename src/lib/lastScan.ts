// Last-scan timestamps per module, persisted in localStorage.
// Powers the Dashboard "Last Scan Dates" strip.

export type ScanModule =
  | "smart-clean"
  | "system"
  | "large-files"
  | "duplicates"
  | "disk-space"
  | "apps";

const KEY = "devdisk.lastScans";

type ScanMap = Partial<Record<ScanModule, number>>;

function read(): ScanMap {
  try {
    return JSON.parse(localStorage.getItem(KEY) ?? "{}") as ScanMap;
  } catch {
    return {};
  }
}

export function markScanned(module: ScanModule): void {
  const map = read();
  map[module] = Date.now();
  localStorage.setItem(KEY, JSON.stringify(map));
}

export function lastScanned(module: ScanModule): number | null {
  return read()[module] ?? null;
}

export function allLastScans(): ScanMap {
  return read();
}
