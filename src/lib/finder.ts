// The state every "look through a folder" page shares.

import { useEffect, useState } from "react";
import { markScanned } from "./lastScan";
import type { ScanModule } from "./lastScan";
import { loadSettings } from "./settings";
import type { Settings } from "./types";
import { isCancelled } from "../components/ScanProgress";

export function useFinder<T>(name: ScanModule, look: (root: string) => Promise<T>, onSettings?: (s: Settings) => void) {
  const [state, setState] = useState<"idle" | "scanning" | "done" | "error">("idle");
  const [result, setResult] = useState<T | null>(null);
  const [error, setError] = useState("");
  const [root, setRoot] = useState("~");

  useEffect(() => { void loadSettings().then((s) => { setRoot(s.scan_root || "~"); onSettings?.(s); }); }, []);

  async function scan(where: string = root) {
    setState("scanning"); setResult(null); setError("");
    try {
      setResult(await look(where));
      setState("done");
      markScanned(name);
    } catch (e) {
      if (isCancelled(e)) { setState("idle"); return; }
      setError(String(e)); setState("error");
    }
  }
  return { state, result, setResult, error, root, setRoot, scan };
}
