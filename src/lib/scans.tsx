// Scan results and choices, kept above the pages: leaving a page loses
// nothing, and the Assistant and the cleaning pages always agree.

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import { api } from "./api";
import { buildSections, tickedByDefault } from "./junk";
import { onTopic } from "./intent";
import { without } from "./once";
import type { Topic } from "./intent";
import type { JunkItem, JunkSection } from "./junk";
import { markScanned } from "./lastScan";
import { isCancelled } from "../components/ScanProgress";
import { trashedIds } from "../components/Dialogs";
import type {
  AdminTask, DrivesScanResult, ExecReport, HealthInfo, Inventory, SystemScanResult, SystemStats, ToolCache,
  UserScanResult, Verdict,
} from "./types";

export type Part = "system" | "user" | "drives" | "tools" | "inventory" | "admin";
export const SYSTEM_PARTS: Part[] = ["system", "user", "drives", "admin"];
export const DEVELOPER_PARTS: Part[] = ["tools", "drives", "inventory"];
export const ALL_PARTS: Part[] = ["system", "user", "drives", "admin", "tools", "inventory"];

interface Data {
  system: SystemScanResult | null;
  user: UserScanResult | null;
  drives: DrivesScanResult | null;
  tools: ToolCache[] | null;
  inventory: Inventory | null;
  admin: AdminTask[] | null;
}
const EMPTY: Data = { system: null, user: null, drives: null, tools: null, inventory: null, admin: null };

const RUN: { [K in Part]: () => Promise<Data[K]> } = {
  system: api.scanSystem,
  user: api.scanUser,
  drives: api.scanDrives,
  tools: api.listToolCaches,
  inventory: api.scan,
  admin: api.listAdminTasks,
};

export type AiState = "idle" | "running" | "done" | "skipped" | "error";

interface Scans {
  data: Data;
  running: Set<Part>;
  errors: Partial<Record<Part, string>>;
  scannedAt: Partial<Record<Part, number>>;
  /** Resolves when all are finished; false if the user cancelled one. */
  scan: (parts: Part[]) => Promise<boolean>;
  sections: { system: JunkSection[]; developer: JunkSection[] };
  isTicked: (i: JunkItem) => boolean;
  tick: (items: JunkItem[], on: boolean) => void;
  /** Things the user told the Assistant to leave alone. */
  spared: Topic[];
  setSpared: (topics: Topic[]) => void;
  /** Drop what is gone and measure again what changed. */
  afterClean: (report: ExecReport, items: JunkItem[]) => void;
  ai: { state: AiState; error: string; verdicts: Verdict[] };
  reviewWithAi: (inv?: Inventory | null) => Promise<void>;
  skipAi: () => void;
  stats: SystemStats | null;
  health: HealthInfo | null;
  refresh: () => void;
}

const Context = createContext<Scans | null>(null);

export function useScans(): Scans {
  const v = useContext(Context);
  if (!v) throw new Error("useScans outside ScansProvider");
  return v;
}

export function ScansProvider({ children }: { children: ReactNode }) {
  const [data, setData] = useState<Data>(EMPTY);
  const [running, setRunning] = useState<Set<Part>>(new Set());
  const [errors, setErrors] = useState<Scans["errors"]>({});
  const [scannedAt, setScannedAt] = useState<Scans["scannedAt"]>({});
  const [spared, setSpared] = useState<Topic[]>([]);
  const [choices, setChoices] = useState<Map<string, boolean>>(new Map());
  const [ai, setAi] = useState<Scans["ai"]>({ state: "idle", error: "", verdicts: [] });
  const [stats, setStats] = useState<SystemStats | null>(null);
  const [health, setHealth] = useState<HealthInfo | null>(null);
  const jobs = useRef(new Map<Part, Promise<boolean>>());
  const aiRun = useRef(0);

  const refresh = useCallback(() => {
    api.getSystemStats().then(setStats).catch(() => {});
    api.getHealth().then(setHealth).catch(() => {});
  }, []);

  useEffect(() => {
    refresh();
    const t = window.setInterval(() => { api.getSystemStats().then(setStats).catch(() => {}); }, 30_000);
    return () => window.clearInterval(t);
  }, [refresh]);

  const scanOne = useCallback((part: Part): Promise<boolean> => {
    const already = jobs.current.get(part);
    if (already) return already;
    const job = (async () => {
      setRunning((p) => new Set(p).add(part));
      setErrors((p) => ({ ...p, [part]: undefined }));
      try {
        const result = await RUN[part]();
        setData((p) => ({ ...p, [part]: result }));
        setScannedAt((p) => ({ ...p, [part]: Date.now() }));
        if (part === "inventory") { aiRun.current++; setAi({ state: "idle", error: "", verdicts: [] }); }
        return true;
      } catch (e) {
        if (isCancelled(e)) return false;
        setErrors((p) => ({ ...p, [part]: String(e) }));
        return true;
      } finally {
        jobs.current.delete(part);
        setRunning((p) => { const n = new Set(p); n.delete(part); return n; });
      }
    })();
    jobs.current.set(part, job);
    return job;
  }, []);

  const scan = useCallback(async (parts: Part[]) => {
    const done = await Promise.all(parts.map(scanOne));
    if (parts.includes("system")) markScanned("system");
    if (parts.includes("inventory")) markScanned("smart-clean");
    return done.every(Boolean);
  }, [scanOne]);

  const sections = useMemo(() => buildSections({ ...data, verdicts: ai.verdicts }), [data, ai.verdicts]);
  const sparedIds = useMemo(() => new Set([...sections.system, ...sections.developer].flatMap((s) =>
    s.items.filter((i) => onTopic(spared, s.id, i.name, i.path)).map((i) => i.id))), [sections, spared]);

  const isTicked = useCallback(
    (i: JunkItem) => i.safety !== "keep" && (choices.get(i.id) ?? (tickedByDefault(i) && !sparedIds.has(i.id))),
    [choices, sparedIds],
  );
  const tick = useCallback((items: JunkItem[], on: boolean) => {
    setChoices((p) => {
      const n = new Map(p);
      items.filter((i) => i.safety !== "keep").forEach((i) => n.set(i.id, on));
      return n;
    });
  }, []);

  const afterClean = useCallback((report: ExecReport, items: JunkItem[]) => {
    if (report.dry_run) return;
    const removed = trashedIds(report);
    const paths = items.filter((i) => i.how === "trash" && removed.has(i.id)).map((i) => i.path);
    if (paths.length > 0) setData((p) => without(p, paths));
    // A choice was about the old folder. If it comes back, it is judged anew.
    setChoices((p) => new Map([...p].filter(([id]) => !removed.has(id))));
    const parts: Part[] = [];
    if (items.some((i) => i.ref && i.how !== "admin")) parts.push("tools");
    if (items.some((i) => i.how === "admin")) parts.push("admin");
    if (parts.length > 0) void scan(parts);
    refresh();
  }, [scan, refresh]);

  const reviewWithAi = useCallback(async (inv?: Inventory | null) => {
    const target = inv ?? data.inventory;
    if (!target) return;
    const run = ++aiRun.current;
    setAi({ state: "running", error: "", verdicts: [] });
    try {
      const verdicts = await api.categorize(target);
      if (aiRun.current === run) setAi({ state: "done", error: "", verdicts });
    } catch (e) {
      if (aiRun.current === run) setAi({ state: "error", error: String(e), verdicts: [] });
    }
  }, [data.inventory]);

  const skipAi = useCallback(() => {
    aiRun.current++;
    setAi({ state: "skipped", error: "", verdicts: [] });
  }, []);

  const value: Scans = {
    data, running, errors, scannedAt, scan, sections, isTicked, tick, spared, setSpared, afterClean,
    ai, reviewWithAi, skipAi, stats, health, refresh,
  };
  return <Context.Provider value={value}>{children}</Context.Provider>;
}
