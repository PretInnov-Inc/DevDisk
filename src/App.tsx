import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "./lib/api";
import { fmt } from "./lib/format";
import { ScansProvider, useScans } from "./lib/scans";
import { loadSettings } from "./lib/settings";
import { AppsPage } from "./components/AppsPage";
import { AssistantPage, ChatProvider } from "./components/AssistantPage";
import { DeveloperPage } from "./components/DeveloperPage";
import { SimpleConfirm } from "./components/Dialogs";
import { DiskMapPage } from "./components/DiskMapPage";
import { DuplicatesPage } from "./components/DuplicatesPage";
import { HistoryPage } from "./components/HistoryPage";
import { Home } from "./components/Home";
import { JunkCleanerProvider } from "./components/JunkList";
import { LargeFilesPage } from "./components/LargeFilesPage";
import { RepairsPage } from "./components/RepairsPage";
import { SettingsPage } from "./components/SettingsPage";
import { SetupScreen } from "./components/SetupScreen";
import { PAGES, Sidebar } from "./components/Sidebar";
import type { Page } from "./components/Sidebar";
import { StartupPage } from "./components/StartupPage";
import { StatusPage } from "./components/StatusPage";
import { SystemUserPage } from "./components/SystemUserPage";
import { UpdatesPage } from "./components/UpdatesPage";
import { Notice, Spinner } from "./components/ui";

/** Pages that keep their results and choices while another page is open. */
const KEPT = {
  "large-files": LargeFilesPage, duplicates: DuplicatesPage, apps: AppsPage, updates: UpdatesPage, "disk-map": DiskMapPage, startup: StartupPage,
};

export interface Toast { text: string; kind: "good" | "bad" | "info" }

function Shell({ first }: { first: Page }) {
  const { health, refresh } = useScans();
  const [page, setPage] = useState<Page>(first);
  const [visited, setVisited] = useState<Set<Page>>(new Set());
  const [toast, setToast] = useState<Toast | null>(null);
  const [emptying, setEmptying] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  const main = useRef<HTMLElement>(null);

  useEffect(() => {
    setVisited((p) => (p.has(page) ? p : new Set(p).add(page)));
    main.current?.scrollTo(0, 0);
  }, [page]);
  useEffect(() => {
    const off = listen<string>("open-page", (e) => { if (PAGES.includes(e.payload as Page)) setPage(e.payload as Page); });
    return () => { off.then((f) => f()).catch(() => {}); };
  }, []);

  function say(text: string, kind: Toast["kind"] = "good") {
    setToast({ text, kind });
    // restart the clock so an older toast's timer cannot hide a newer one
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setToast(null), kind === "bad" ? 9000 : 5000);
  }

  async function emptyTrash() {
    setEmptying(false);
    try {
      const freed = await api.emptyTrash();
      say(freed > 0 ? `The Trash is empty. ${fmt(freed)} erased for good.` : "The Trash is empty.");
    } catch (e) { say(`The Trash was not emptied: ${e}`, "bad"); }
    refresh();
  }

  async function purge() {
    try {
      await api.purgeMemory();
      say("The memory cache was freed.");
      window.setTimeout(refresh, 1500);
    } catch (e) { say(`Memory was not freed: ${e}`, "bad"); }
  }

  const askEmpty = () => setEmptying(true);
  return (
    <div className="shell">
      <Sidebar page={page} onPage={setPage} />
      <main ref={main} className={page === "assistant" ? "chatting" : ""}>
        <div className="drag" data-tauri-drag-region />
        <div className="page">
          {page === "home" && <Home onPage={setPage} onPurge={purge} onEmptyTrash={askEmpty} />}
          {page === "assistant" && <AssistantPage onPage={setPage} onEmptyTrash={askEmpty} />}
          {page === "system" && <SystemUserPage onEmptyTrash={askEmpty} />}
          {page === "developer" && <DeveloperPage />}
          {(Object.keys(KEPT) as (keyof typeof KEPT)[]).filter((id) => id === page || visited.has(id)).map((id) => {
            const Kept = KEPT[id];
            return <div key={id} hidden={id !== page}><Kept /></div>;
          })}
          {page === "status" && <StatusPage />}
          {page === "repairs" && <RepairsPage />}
          {page === "history" && <HistoryPage onSay={say} />}
          {page === "settings" && <SettingsPage onSay={say} />}
        </div>
      </main>

      {emptying && (
        <SimpleConfirm title="Empty the Trash?" confirmLabel="Empty the Trash" onCancel={() => setEmptying(false)} onConfirm={emptyTrash}>
          This erases <strong>everything</strong> in the Trash on every drive
          {health && health.trash_size > 0 ? ` (${fmt(health.trash_size)})` : ""}, also what you put there yourself. It cannot be undone.
        </SimpleConfirm>
      )}
      {toast && <div className="toast" role="status"><Notice kind={toast.kind}>{toast.text}</Notice></div>}
    </div>
  );
}

export default function App() {
  const [screen, setScreen] = useState<"booting" | "setup" | "main">("booting");
  const [first, setFirst] = useState<Page>("home");

  useEffect(() => {
    void loadSettings();
    // Opened from the menu bar: go straight to what was asked for.
    const off = listen<string>("open-page", (e) => {
      if (PAGES.includes(e.payload as Page)) { setFirst(e.payload as Page); setScreen("main"); }
    });
    api.checkSetup()
      .then((s) => setScreen((now) => (now === "booting" ? (s.all_ready ? "main" : "setup") : now)))
      .catch(() => setScreen((now) => (now === "booting" ? "setup" : now)));
    return () => { off.then((f) => f()).catch(() => {}); };
  }, []);

  if (screen === "booting") return <div className="booting" data-tauri-drag-region><Spinner size={26} /></div>;
  if (screen === "setup") return <SetupScreen onDone={() => setScreen("main")} />;
  return (
    <ScansProvider>
      <JunkCleanerProvider>
        <ChatProvider><Shell first={first} /></ChatProvider>
      </JunkCleanerProvider>
    </ScansProvider>
  );
}
