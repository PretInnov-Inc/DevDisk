// Shared formatting helpers — single source of truth for size/path display.

/** Human-readable byte size with TB support (2 TB volumes ≠ "2000.0 GB"). */
export function fmt(bytes: number): string {
  if (bytes >= 1e12) return `${(bytes / 1e12).toFixed(2)} TB`;
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(0)} MB`;
  if (bytes >= 1e3) return `${(bytes / 1e3).toFixed(0)} KB`;
  return `${bytes} B`;
}

/** A network rate measured in MB/s, shown in the unit that fits. */
export function rate(mbs: number): string {
  return mbs >= 1 ? `${mbs.toFixed(1)} MB/s` : `${(mbs * 1000).toFixed(0)} KB/s`;
}

/** Abbreviate the home directory in a path. */
export function shortPath(p: string): string {
  return p.replace(/^\/Users\/[^/]+/, "~");
}

/** "3 days ago" style relative time from an ISO string or epoch ms. */
export function timeAgo(when: string | number | null | undefined): string {
  if (when === null || when === undefined || when === "") return "Never";
  const t = typeof when === "number" ? when : Date.parse(when);
  if (Number.isNaN(t)) return "Never";
  const diff = Date.now() - t;
  const mins = Math.floor(diff / 60_000);
  if (mins < 1) return "Just now";
  if (mins < 60) return `${mins} min ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours} hr${hours > 1 ? "s" : ""} ago`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days} day${days > 1 ? "s" : ""} ago`;
  const months = Math.floor(days / 30);
  return `${months} month${months > 1 ? "s" : ""} ago`;
}

/** "3 items", "1 app". */
export function count(n: number, one: string, many = `${one}s`): string {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}
