// Typed wrappers around tauri invoke — keeps command names and arg shapes in one place.

import { invoke } from "@tauri-apps/api/core";
import type {
  AccessState,
  UpdateDone,
  UpdateTouched,
  UpdatesState,
  AiStatus,
  AiTestResult,
  AppPlan,
  AppRow,
  BackgroundCheck,
  BackgroundState,
  PermissionList,
  StartupJob,
  StartupList,
  Action,
  AdminTask,
  DrivesScanResult,
  DupRemoval,
  DiskTreeNode,
  DuplicateScanResult,
  ExecReport,
  FanState,
  FlushResult,
  FullStatus,
  HealthInfo,
  Inventory,
  ToolCache,
  LargeFilesScanResult,
  RestoreEntry,
  ScanKind,
  SensorPatch,
  Settings,
  SetupStatus,
  SystemScanResult,
  SystemStats,
  UserScanResult,
  Verdict,
} from "./types";
import { shareUnfinished } from "./share";

export const api = {
  // ── Core scan pipeline ──────────────────────────────────────────────────────
  scan: () =>
    invoke<Inventory>("scan"),

  categorize: (inv: Inventory) =>
    invoke<Verdict[]>("categorize", { inv }),

  /** Installed apps, quick, no full scan needed */
  listApps: () =>
    invoke<AppRow[]>("list_apps"),

  /** Icon as a data URL */
  appIcon: (path: string) =>
    invoke<string | null>("app_icon", { path }),

  /** What belongs to the app at this path, and why. Changes nothing. */
  planUninstall: (path: string) =>
    invoke<AppPlan>("plan_uninstall", { path }),

  /** Steps arrive as `uninstall-step` events. `force` ends an app that will not quit. */
  uninstallApp: (path: string, items: string[], dryRun: boolean, force: boolean) =>
    invoke<ExecReport>("uninstall_app", { path, items, dryRun, force }),

  /** Put one item of a past cleanup back where it was */
  putBack: (startedAt: string, path: string) =>
    invoke<void>("put_back", { startedAt, path }),

  execute: (actionsList: Action[], dryRun: boolean) =>
    invoke<ExecReport>("execute", { actionsList, dryRun }),

  /** Remove duplicates — backend re-verifies a kept copy survives, byte for byte */
  removeDuplicates: (groups: DupRemoval[], dryRun: boolean) =>
    invoke<ExecReport>("remove_duplicates", { groups, dryRun }),

  /** Open System Settings at Privacy & Security → Full Disk Access */
  openFullDiskAccessSettings: () =>
    invoke<void>("open_full_disk_access_settings"),

  /** Stop a running scan; its promise then rejects with "Scan cancelled" */
  cancelScan: (kind: ScanKind) =>
    invoke<boolean>("cancel_scan", { kind }),

  readRestoreLog: () =>
    invoke<RestoreEntry[]>("read_restore_log"),

  // ── New feature scan commands ───────────────────────────────────────────────
  /** System junk: crash reports, Xcode DerivedData, iOS backups, temp files */
  scanSystem: () =>
    invoke<SystemScanResult>("scan_system"),

  /** User files: Downloads, browser caches, Mail, Trash size */
  scanUser: () =>
    invoke<UserScanResult>("scan_user"),

  /** Junk on every connected drive, and why a drive was left alone */
  scanDrives: () =>
    invoke<DrivesScanResult>("scan_drives"),

  /** Administrator tasks and what each would affect — needs no password */
  listAdminTasks: () =>
    invoke<AdminTask[]>("list_admin_tasks"),

  /** Preview or run administrator tasks. A live run shows macOS's password prompt */
  runAdminTasks: (ids: string[], dryRun: boolean) =>
    invoke<ExecReport>("run_admin_tasks", { ids, dryRun }),

  /** Which assistant ability an unclear message asks for ("unknown" if AI is off) */
  assistantInterpret: (message: string) =>
    invoke<string>("assistant_interpret", { message }),

  /** Large files above minSizeMb threshold under root path */
  scanLargeFiles: (root: string, minSizeMb: number) =>
    invoke<LargeFilesScanResult>("scan_large_files", { root, minSizeMb }),

  /** MD5-based duplicate finder */
  scanDuplicates: (root: string) =>
    invoke<DuplicateScanResult>("scan_duplicates", { root }),

  /** Folder size tree for disk space visualization */
  getDiskTree: (root: string, depth: number) =>
    invoke<DiskTreeNode>("get_disk_tree", { root, depth }),

  /** Live memory, CPU, volumes snapshot */
  getSystemStats: shareUnfinished(() =>
    invoke<SystemStats>("get_system_stats")),

  /** Names of currently running GUI apps (for "close X before cleaning" warnings) */
  getRunningApps: () =>
    invoke<string[]>("get_running_apps"),

  /** Drop the file cache macOS keeps in memory — administrator prompt */
  purgeMemory: () =>
    invoke<void>("purge_memory"),

  /** Open path in macOS Finder */
  openInFinder: (path: string) =>
    invoke<void>("open_in_finder", { path }),

  /** macOS Quick Look preview panel */
  quickLook: (path: string) =>
    invoke<void>("quick_look", { path }),

  /** Post a macOS user notification */
  notify: (title: string, body: string) =>
    invoke<void>("notify", { title, body }),

  // ── Settings ────────────────────────────────────────────────────────────────
  getSettings: () =>
    invoke<Settings>("get_settings"),

  saveSettings: (settings: Settings) =>
    invoke<void>("save_settings", { settings }),

  // ── AI through LiteLLM ──────────────────────────────────────────────────────
  aiStatus: () =>
    invoke<AiStatus>("ai_status"),

  /** An empty key keeps the stored one. Keys are never sent back. */
  aiConnect: (provider: string, key: string, base: string) =>
    invoke<void>("ai_connect", { provider, key, base }),

  aiDisconnect: (provider: string) =>
    invoke<void>("ai_disconnect", { provider }),

  /** Address and code arrive as `ai-log` events */
  aiSignIn: (provider: string) =>
    invoke<void>("ai_sign_in", { provider }),

  aiInstall: () =>
    invoke<void>("ai_install"),

  aiUninstall: () =>
    invoke<void>("ai_uninstall"),

  aiTest: () =>
    invoke<AiTestResult>("ai_test"),

  aiModels: () =>
    invoke<string[]>("ai_models"),

  // ── Startup and permissions ─────────────────────────────────────────────────
  /** `ask` also reads macOS's own records, behind its password prompt */
  listStartup: (ask: boolean) =>
    invoke<StartupList>("list_startup", { ask }),

  switchStartup: (id: string, on: boolean) =>
    invoke<void>("switch_startup", { id, on }),

  removeStartup: (id: string) =>
    invoke<void>("remove_startup", { id }),

  addLoginItem: (appPath: string) =>
    invoke<void>("add_login_item", { appPath }),

  saveStartupJob: (job: StartupJob) =>
    invoke<void>("save_startup_job", { job }),

  listPermissions: () =>
    invoke<PermissionList>("list_permissions"),

  resetPermission: (service: string, bundleId: string) =>
    invoke<void>("reset_permission", { service, bundleId }),

  openSettingsPane: (pane: string) =>
    invoke<void>("open_settings_pane", { pane }),

  // ── Menu bar ────────────────────────────────────────────────────────────────
  accessState: () =>
    invoke<AccessState>("access_state"),

  // ── Updates ─────────────────────────────────────────────────────────────────

  updatesState: () =>
    invoke<UpdatesState>("updates_state"),
  checkUpdates: () =>
    invoke<UpdatesState>("check_updates"),
  previewUpdate: (id: string) =>
    invoke<UpdateTouched[]>("preview_update", { id }),
  /** careful: skip what would touch a running program or a database */
  installUpdates: (ids: string[], careful: boolean) =>
    invoke<UpdateDone[]>("install_updates", { ids, careful }),
  openUpdate: (id: string) =>
    invoke<void>("open_update", { id }),

  backgroundState: () =>
    invoke<BackgroundState>("background_state"),

  backgroundCheck: () =>
    invoke<BackgroundCheck>("background_check"),

  showMain: (page?: string) =>
    invoke<void>("show_main", { page: page ?? null }),

  quitApp: () =>
    invoke<void>("quit_app"),

  /** Full system status — health, CPU per-core, GPU, memory, thermal, processes */
  getFullStatus: () =>
    invoke<FullStatus>("get_full_status"),

  /** One-time admin-authorized powermetrics sample (native password prompt) */
  authorizeSensors: () =>
    invoke<SensorPatch>("authorize_sensors"),

  /** Install the macmon sensor helper via Homebrew */
  installMacmon: () =>
    invoke<void>("install_macmon"),

  /** Live fan state (count, RPM, min/max, mode) — no privileges needed */
  getFanState: () =>
    invoke<FanState>("get_fan_state"),

  /** Change fan mode: "auto" | "cool" (60%) | "max" — admin password prompt */
  setFanMode: (mode: "auto" | "cool" | "max") =>
    invoke<string>("set_fan_mode", { mode }),

  // ── Trash / health / maintenance ────────────────────────────────────────────
  /** Empty macOS Trash via Finder. Returns approximate bytes freed. */
  emptyTrash: () =>
    invoke<number>("empty_trash"),

  /** Health score, uptime, trash size, swap (from `mo status`) */
  getHealth: shareUnfinished(() =>
    invoke<HealthInfo>("get_health")),

  /** Run a maintenance task: quicklook | launchservices | dns | dock | finder | purge */
  runMaintenance: (task: string) =>
    invoke<string>("run_maintenance", { task }),

  /** Dev-tool caches (npm, pip, brew, …) with sizes */
  listToolCaches: () =>
    invoke<ToolCache[]>("list_tool_caches"),

  /** Clean one tool's cache with its own command, or preview that */
  flushToolCache: (id: string, dryRun: boolean) =>
    invoke<FlushResult>("flush_tool_cache", { id, dryRun }),

  /** Non-destructive preview of `mo optimize` */
  optimizePreview: () =>
    invoke<string>("optimize_preview"),

  /** Full `mo optimize` run (auto-confirms prompts) */
  optimizeRun: () =>
    invoke<string>("optimize_run"),

  // ── Setup ───────────────────────────────────────────────────────────────────
  checkSetup: () =>
    invoke<SetupStatus>("check_setup"),

  installMole: () =>
    invoke<void>("install_mole"),
};
