// Keeping overlapping scan results honest: nothing listed twice, nothing
// still listed after it is gone. No imports at run time, so `npm test` covers it.

import type { JunkItem, JunkSection } from "./junk";

/**
 * Two scans can find the same folder, or one inside the other. An item inside
 * a listed one is dropped. A folder around listed items counts only what is
 * left of it, and is never ticked by itself: removing it would take those
 * items along, whatever was decided about them.
 */
export function listOnce(sections: JunkSection[]): JunkSection[] {
  const seen: { path: string; size: number; item: JunkItem }[] = [];
  const inside = (child: string, parent: string) => child === parent || child.startsWith(parent + "/");
  return sections
    .map((s) => ({
      ...s,
      items: s.items.flatMap((i) => {
        const real = i.how === "tool" ? i.note ?? "" : i.path;
        if (i.how === "admin" || !real.startsWith("/")) return [i];
        const around = seen.find((x) => inside(real, x.path));
        if (around) {
          // The outer row now speaks for this one, so it inherits its doubts.
          if (i.safety !== "safe" && around.item.safety === "safe") {
            around.item.safety = "review";
            around.item.caution = `Contains ${i.name}. ${i.caution ?? ""}`.trim();
          }
          around.item.inUse ??= i.inUse;
          return [];
        }
        const within = seen.filter((x) => inside(x.path, real));
        const size = Math.max(i.size - within.reduce((n, x) => n + x.size, 0), 0);
        if (within.length > 0 && size < 1_000_000) return [];
        const row: JunkItem = within.length === 0 ? { ...i } : {
          ...i, size, safety: i.safety === "keep" ? "keep" : "review",
          caution: `Also removes what is listed separately: ${within.map((x) => x.item.name).join(", ")}.${i.caution ? ` ${i.caution}` : ""}`,
        };
        seen.push({ path: real, size: row.size, item: row });
        return [row];
      }),
    }))
    .map((s) => ({ ...s, items: s.items.sort((a, b) => b.size - a.size) }))
    .filter((s) => s.items.length > 0);
}

/** The scan results minus everything at or below the removed paths. */
export function without<T>(value: T, removed: string[]): T {
  const gone = (p: unknown) => typeof p === "string" && removed.some((r) => p === r || p.startsWith(r + "/"));
  if (Array.isArray(value)) {
    return value.filter((x) => !gone(x?.path) && !gone(x?.root)).map((x) => without(x, removed)) as T;
  }
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, without(v, removed)])) as T;
  }
  return value;
}
