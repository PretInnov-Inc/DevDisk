// One model for everything DevDisk can clean, whatever found it and however it
// is removed. The two cleaning pages and the Assistant all show these
// sections, so a rule set here holds everywhere.

import { api } from "./api";
import { fmt } from "./format";
import { listOnce } from "./once";
import type { IconName } from "../components/Icon";
import type {
  AdminTask, CleanableEntry, DrivesScanResult, ExecReport, Inventory, ItemResult, LargeFileEntry,
  SystemScanResult, ToolCache, UserScanResult, Verdict,
} from "./types";

/** safe = ticked for you · review = your decision · keep = cannot be ticked */
export type Safety = "safe" | "review" | "keep";

export interface JunkItem {
  id: string;
  name: string;
  /** Folder or file, or for a tool the command that will run. */
  path: string;
  size: number;
  /** False when nobody can say how much this would free. */
  sizeKnown: boolean;
  safety: Safety;
  /** Why removing this needs a thought. */
  caution?: string;
  /** Something is using it right now. Never ticked for you. */
  inUse?: string;
  note?: string;
  date?: string;
  verdict?: Verdict;
  /** trash = moved to the Trash · tool = the tool's own clean command · admin = needs the password */
  how: "trash" | "tool" | "admin";
  /** Tool id or administrator task id. */
  ref?: string;
}

export interface JunkSection {
  id: string;
  icon: IconName;
  label: string;
  desc: string;
  group: "System" | "Your files" | "Other drives" | "Administrator" | "Developer caches" | "Projects and tools";
  items: JunkItem[];
}

export interface JunkSources {
  system: SystemScanResult | null;
  user: UserScanResult | null;
  drives: DrivesScanResult | null;
  tools: ToolCache[] | null;
  inventory: Inventory | null;
  admin: AdminTask[] | null;
  verdicts: Verdict[];
}

// ── Building ─────────────────────────────────────────────────────────────────

const ADMIN_NOTE = "Deleted for good. macOS asks for an administrator password.";

/** pnpm links its store into every project, so the size is an upper limit. */
const sharesSpace = (path: string) =>
  /pnpm/.test(path) ? "Shared with your projects' node_modules, so less may be freed" : undefined;

function entry(e: CleanableEntry, safety: Safety = "safe"): JunkItem {
  return {
    id: e.path, name: e.label, path: e.path, size: e.size, sizeKnown: true, how: "trash",
    safety: e.caution ? "review" : safety,
    caution: e.caution ?? undefined, inUse: e.in_use ?? undefined, date: e.last_modified,
    note: sharesSpace(e.path),
  };
}

function file(f: LargeFileEntry, caution: string): JunkItem {
  return {
    id: f.path, name: f.name, path: f.path, size: f.size, sizeKnown: true, how: "trash",
    safety: "review", caution: f.caution ?? caution, date: f.last_modified,
  };
}

function driveItems(d: DrivesScanResult | null, pick: "caches" | "installers" | "partial_downloads" | "temp_files") {
  return (d?.drives ?? []).flatMap((r) => r[pick].map((e) => {
    const i = entry(e);
    return { ...i, note: `On ${r.volume.name}${i.note ? `. ${i.note}` : ""}` };
  }));
}

function systemSections(s: JunkSources): JunkSection[] {
  const { system, user, drives, admin } = s;
  const installers = new Set((user?.installers ?? []).map((f) => f.path));
  return [
    { id: "app-caches", icon: "box", label: "App caches", group: "System",
      desc: "Temporary data of ordinary apps. Rebuilt the next time they run.",
      items: (system?.app_caches ?? []).map((e) => entry(e)) },
    { id: "logs", icon: "log", label: "App logs", group: "System",
      desc: "Diagnostic text files. Apps start new ones.",
      items: (system?.system_logs ?? []).map((e) => entry(e)) },
    { id: "crash", icon: "crash", label: "Crash reports", group: "System",
      desc: "Reports about apps that stopped unexpectedly.",
      items: (system?.crash_reports ?? []).map((e) => entry(e)) },
    { id: "temp", icon: "hourglass", label: "Temporary files", group: "System",
      desc: "Left behind by programs and untouched for days.",
      items: (system?.temp_files ?? []).map((e) => entry(e)) },
    { id: "browsers", icon: "globe", label: "Browser caches", group: "Your files",
      desc: "Copies of web pages. Logins, history and bookmarks are not touched.",
      items: (user?.browser_caches ?? []).map((e) => entry(e)) },
    { id: "mail", icon: "mail", label: "Mail downloads", group: "Your files",
      desc: "Attachments you opened from Mail.",
      items: (user?.mail_downloads ?? []).map((e) => entry(e)) },
    { id: "photos", icon: "image", label: "iPhone photo cache", group: "Your files",
      desc: "Converted copies made while syncing.",
      items: (user?.ios_photo_cache ?? []).map((e) => entry(e)) },
    { id: "installers", icon: "disc", label: "Installers", group: "Your files",
      desc: "Disk images and packages, usually not needed after installing.",
      items: (user?.installers ?? []).map((f) => file(f, "Keep it if you may need to install this again.")) },
    { id: "downloads", icon: "download", label: "Downloads", group: "Your files",
      desc: "Your own files. Nothing here is ticked for you.",
      items: (user?.downloads ?? []).filter((f) => !installers.has(f.path))
        .map((f) => file(f, "Your own file, not something that is recreated.")) },
    { id: "backups", icon: "phone", label: "iPhone and iPad backups", group: "Your files",
      desc: "Device backups stored on this Mac.",
      items: (system?.ios_backups ?? []).map((e) => entry(e, "review")) },
    { id: "drive-partial", icon: "puzzle", label: "Unfinished downloads", group: "Other drives",
      desc: "Partial downloads no browser has touched for a week.",
      items: driveItems(drives, "partial_downloads") },
    { id: "drive-temp", icon: "hourglass", label: "Old temporary folders", group: "Other drives",
      desc: "Inside folders called tmp or temp, untouched for a week.",
      items: driveItems(drives, "temp_files") },
    { id: "drive-installers", icon: "disc", label: "Installers on other drives", group: "Other drives",
      desc: "Disk images and packages, usually not needed after installing.",
      items: driveItems(drives, "installers") },
    { id: "admin", icon: "shield", label: "macOS system files", group: "Administrator",
      desc: "Belong to macOS itself, so only an administrator can remove them.",
      items: (admin ?? []).filter((t) => t.kind === "clean" && t.items.length > 0).map(adminItem) },
  ];
}

function adminItem(t: AdminTask): JunkItem {
  return {
    id: `admin:${t.id}`, ref: t.id, how: "admin", name: t.name, path: t.desc,
    size: t.size, sizeKnown: t.size > 0, safety: "review", caution: t.caution ?? undefined,
    note: `${t.items.length} item${t.items.length === 1 ? "" : "s"}. ${ADMIN_NOTE}`,
  };
}

function toolItem(t: ToolCache): JunkItem {
  const command = t.method === "command";
  const known = t.cache_path !== "";
  return {
    id: command ? `tool:${t.id}` : t.cache_path,
    how: command ? "tool" : "trash",
    ref: t.id, name: t.name, path: command ? t.action_label : t.cache_path,
    size: t.cache_size, sizeKnown: known,
    safety: t.caution || !known ? "review" : "safe",
    caution: t.caution ?? undefined, inUse: t.in_use ?? undefined,
    note: command ? (known ? t.cache_path : "The tool reports how much it freed afterwards.") : undefined,
  };
}

const MODELS = "Downloaded AI models. Large, and slow to download again.";

function developerSections(s: JunkSources): JunkSection[] {
  const { inventory: inv, tools, drives } = s;
  const verdicts = new Map(s.verdicts.map((v) => [v.id, v]));
  /** The AI can explain a row or make it stricter. It never ticks one DevDisk would not. */
  const judged = (i: JunkItem): JunkItem => {
    const verdict = verdicts.get(i.id);
    if (!verdict) return i;
    const safety: Safety = verdict.safety === "keep" ? "keep" : verdict.safety === "safe" ? i.safety : "review";
    return { ...i, verdict, safety, caution: safety === "safe" ? i.caution : i.caution ?? (verdict.reason || undefined) };
  };
  const row = (path: string, name: string, size: number, safety: Safety, rest: Partial<JunkItem> = {}): JunkItem =>
    judged({ id: path, path, name, size, sizeKnown: true, how: "trash", safety, ...rest });
  const last = (p: string) => p.split("/").filter(Boolean).pop() ?? p;
  const toolchains = inv?.toolchains ?? [];

  return [
    { id: "tools", icon: "box", label: "Package manager caches", group: "Developer caches",
      desc: "npm, pip, Homebrew and others, cleaned with each tool's own command.",
      items: (tools ?? []).filter((t) => t.cache_size > 0 || t.cache_path === "").map(toolItem) },
    { id: "drive-caches", icon: "drive", label: "Caches on other drives", group: "Developer caches",
      desc: "Tool caches that were moved off the startup disk.",
      items: driveItems(drives, "caches") },
    { id: "xcode", icon: "hammer", label: "Xcode", group: "Developer caches",
      desc: "Build data, device support files, simulators and archives.",
      items: (inv?.xcode ?? []).map((e) => entry(e)) },
    { id: "dev-caches", icon: "box", label: "Other developer caches", group: "Developer caches",
      desc: "Caches of build tools and editors. Rebuilt when needed.",
      items: [
        ...(inv?.app_caches ?? []).filter((c) => !c.redownload_cost)
          .map((c) => row(c.root, c.name, c.size, c.root.startsWith("/Library/") ? "review" : "safe",
            { inUse: c.in_use, date: c.last_used })),
        ...toolchains.filter((t) => t.marker === "cache")
          .map((t) => row(t.root, t.tool, t.size, "safe", { date: t.last_used })),
      ] },
    { id: "projects", icon: "folder", label: "Project build folders", group: "Projects and tools",
      desc: "node_modules, target, venv and similar, on every drive. Your project's build command recreates them.",
      items: (inv?.project_artifacts ?? []).map((p) =>
        row(p.path, p.path.split("/").slice(-2).join("/"), p.size, p.marker && !p.active ? "safe" : "review", {
          inUse: p.in_use, date: p.last_modified,
          note: p.active ? `Worked on recently (${p.last_modified ?? "date unknown"})` : p.regen_hint ? `Comes back with: ${p.regen_hint}` : undefined,
        })) },
    { id: "models", icon: "brain", label: "AI models", group: "Projects and tools", desc: MODELS,
      items: [
        ...toolchains.filter((t) => t.marker === "model-weights")
          .map((t) => row(t.root, t.tool, t.size, "review", { caution: MODELS, date: t.last_used })),
        ...(inv?.app_caches ?? []).filter((c) => c.redownload_cost)
          .map((c) => row(c.root, c.name, c.size, "review", { caution: MODELS, inUse: c.in_use })),
      ] },
    { id: "toolchains", icon: "gear", label: "Installed toolchains", group: "Projects and tools",
      desc: "Whole SDKs and language installs. Remove one only if you stopped using it.",
      items: toolchains.filter((t) => !["model-weights", "config", "cache"].includes(t.marker ?? ""))
        .map((t) => row(t.root, t.tool, t.size, "review",
          { date: t.last_used, caution: "An installed tool, not a cache. You would have to install it again." })) },
    { id: "leftovers", icon: "ghost", label: "Possible leftovers", group: "Projects and tools",
      desc: "Data folders with no matching app. This is a guess, so check each one.",
      items: (inv?.orphans ?? []).map((o) => row(o.path, last(o.path), o.size, "review",
        { date: o.last_modified, caution: "No installed app matches this folder, but that is a guess." })) },
    { id: "unknown", icon: "question", label: "Large items DevDisk does not know", group: "Projects and tools",
      desc: "They may be your own files.",
      items: (inv?.unknown ?? []).filter((u) => u.size >= 50_000_000).map((u) => row(u.path, last(u.path), u.size, "review",
        { date: u.last_modified, caution: "DevDisk does not know what this is. It may be your own work." })) },
  ];
}

const DEVELOPER_GROUPS: JunkSection["group"][] = ["Developer caches", "Projects and tools"];

/** Everything that was found, split over the two pages, each byte listed once. */
export function buildSections(s: JunkSources): { system: JunkSection[]; developer: JunkSection[] } {
  const all = listOnce([...systemSections(s), ...developerSections(s)]);
  return {
    system: all.filter((x) => !DEVELOPER_GROUPS.includes(x.group)),
    developer: all.filter((x) => DEVELOPER_GROUPS.includes(x.group)),
  };
}

// ── Reading ──────────────────────────────────────────────────────────────────

export const bytes = (items: JunkItem[]) => items.reduce((n, i) => n + i.size, 0);
export const allItems = (sections: JunkSection[]) => sections.flatMap((s) => s.items);
export const tickedByDefault = (i: JunkItem) => i.safety === "safe" && !i.inUse;
/** Where an item really is, or "" for an administrator task. */
export const realPath = (i: JunkItem) => (i.how === "tool" ? i.note ?? "" : i.how === "admin" ? "" : i.path);
export const sizeLabel = (i: JunkItem) => (i.sizeKnown ? fmt(i.size) : "size unknown");

/** Why a row is not ticked, or why it is — in one sentence. */
export function explain(i: JunkItem): string {
  if (i.inUse) return `${i.inUse}. Cleaning it now could disturb that, so it is left alone.`;
  if (i.safety === "keep") return i.caution ?? "The review says to keep this.";
  if (i.caution) return i.caution;
  if (i.how === "admin") return ADMIN_NOTE;
  if (i.safety === "review") return i.note ? `${i.note}. Your decision.` : "DevDisk cannot be sure you no longer need it, so it is your decision.";
  if (i.verdict?.reason) return i.verdict.reason;
  return i.how === "tool" ? `A cache. ${i.name} fills it again when needed.` : "A cache or temporary file. It is recreated when needed.";
}

// ── Running ──────────────────────────────────────────────────────────────────

/** Remove (or preview removing) items, each in the way that suits it, as one report. */
export async function runJunk(items: JunkItem[], dryRun: boolean): Promise<ExecReport> {
  const results: ItemResult[] = [];
  const warnings: string[] = [];
  const add = (r: ExecReport) => { results.push(...r.results); warnings.push(...r.warnings); };
  const fail = (i: JunkItem, e: unknown) =>
    results.push({ id: i.id, path: i.name, status: "failed", message: String(e), size: i.size });

  // Administrator first: if the password prompt is cancelled the rest still runs.
  const admin = items.filter((i) => i.how === "admin");
  if (admin.length > 0) {
    try { add(await api.runAdminTasks(admin.map((i) => i.ref!), dryRun)); }
    catch (e) { admin.forEach((i) => fail(i, e)); }
  }
  const paths = items.filter((i) => i.how === "trash");
  if (paths.length > 0) {
    try {
      add(await api.execute(paths.map((i) => ({ id: i.id, path: i.path, action_type: "clean" as const, size: i.size })), dryRun));
    } catch (e) { paths.forEach((i) => fail(i, e)); }
  }
  const tools = items.filter((x) => x.how === "tool");
  const clean = async (i: JunkItem) => {
    try {
      const r = await api.flushToolCache(i.ref!, dryRun);
      if (r.ok && r.freed_bytes === null) warnings.push(`${i.name} did not say how much it ${dryRun ? "would free" : "freed"}.`);
      results.push({
        id: i.id, path: `${i.name}: ${i.path}`, size: r.freed_bytes ?? 0, message: r.output,
        status: !r.ok ? "failed" : dryRun ? "would_delete" : "deleted",
      });
    } catch (e) { fail(i, e); }
  };
  // Live, one at a time: package managers lock each other out. A preview only measures.
  if (dryRun) await Promise.all(tools.map(clean));
  else for (const i of tools) await clean(i);

  const count = (...st: string[]) => results.filter((r) => st.includes(r.status));
  const trashed = count("trashed", "would_trash");
  const removed = count("deleted", "would_delete");
  return {
    dry_run: dryRun, actions_attempted: results.length, results, warnings, mole_output: "",
    trashed: trashed.length, removed: removed.length,
    skipped: count("missing", "covered", "done", "would_run").length,
    failed: count("failed", "blocked").length, blocked: count("blocked").length,
    freed_bytes: [...trashed, ...removed].reduce((n, r) => n + r.size, 0),
  };
}

/** One colour per kind of finding, the same on every page. */
export const HUE: Record<JunkSection["group"], string> = {
  "System": "var(--sky)", "Your files": "var(--iris)", "Other drives": "var(--mint)", "Administrator": "var(--slate)",
  "Developer caches": "var(--ember)", "Projects and tools": "var(--rose)",
};
