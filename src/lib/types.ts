// The shapes the Rust side sends. Keep in step with src-tauri/src/types.rs.

export interface VolumeInfo {
  name: string;
  mount: string;
  total: number;
  free: number;
  used_percent: number;
  role: "startup" | "data" | "backup" | "read-only" | "locked" | "";
  /** Why DevDisk leaves this drive alone (empty = it does not). */
  note: string;
}

export interface SubdirEntry {
  path: string;
  size: number;
}

export interface ToolchainEntry {
  tool: string;
  root: string;
  size: number;
  size_source: string;
  last_used?: string;
  marker?: string;
  subdirs: SubdirEntry[];
}

export interface AppCacheEntry {
  name: string;
  root: string;
  size: number;
  last_used?: string;
  redownload_cost?: string;
  /** Why this should wait: something is using it right now. */
  in_use?: string;
}

export interface ProjectArtifact {
  path: string;
  size: number;
  marker?: string;
  regen_hint?: string;
  /** Day of the most recent change seen in the project. */
  last_modified?: string;
  /** The project was worked on recently — never pre-selected. */
  active?: boolean;
  in_use?: string;
}

export interface OrphanEntry {
  path: string;
  size: number;
  owner_app_present: boolean;
  last_modified?: string;
}

export interface UnknownEntry {
  path: string;
  size: number;
  last_modified?: string;
}

export interface Inventory {
  scanned_at: string;
  volumes: VolumeInfo[];
  toolchains: ToolchainEntry[];
  app_caches: AppCacheEntry[];
  xcode: CleanableEntry[];
  project_artifacts: ProjectArtifact[];
  orphans: OrphanEntry[];
  unknown: UnknownEntry[];
  /** Parts of the scan that could not be done, in plain words. */
  warnings: string[];
}

// ── AI verdict types ──────────────────────────────────────────────────────────

export type VerdictCategory =
  | "regenerable"
  | "rebuildable"
  | "cache"
  | "model-weights"
  | "config"
  | "risky"
  | "unknown";

export type VerdictSafety = "safe" | "confirm" | "keep";

export interface Verdict {
  id: string;
  category: VerdictCategory;
  safety: VerdictSafety;
  reclaim: number;
  regen: string;
  reason: string;
  confidence: number;
  /** What the model itself recommended, before DevDisk's safety policy. */
  ai_safety?: VerdictSafety | "";
  /** The model recommends removal but policy holds it for review — a hint, never a selection. */
  suggested?: boolean;
}

// ── Scan progress ─────────────────────────────────────────────────────────────

export type ScanKind = "inventory" | "system" | "user" | "large" | "duplicates" | "tree" | "drives";

export interface ScanProgressEvent {
  kind: ScanKind;
  phase: string;
  items: number;
  current: string;
}

// ── Action / execution types ──────────────────────────────────────────────────

export type ActionType = "clean";

export interface Action {
  id: string;
  path: string;
  action_type: ActionType;
  size: number;
}

export type ItemStatus =
  | "trashed"      // moved to the Trash and verified gone
  | "would_trash"  // preview only
  | "deleted"      // erased without the Trash (app data, by explicit choice)
  | "would_delete" // preview only
  | "blocked"      // refused by the safety guard
  | "done"         // a repair task that removes nothing
  | "would_run"
  | "missing"      // no longer exists
  | "covered"      // inside another selected folder / selected twice
  | "failed";      // the system refused, or the item is still there

/** What happened to ONE requested item — the only source of truth for the UI. */
export interface ItemResult {
  id: string;
  path: string;
  status: ItemStatus;
  message: string;
  size: number;
  /** Where it is in the Trash. */
  trash?: string;
}

export interface ExecReport {
  dry_run: boolean;
  actions_attempted: number;
  removed: number;
  /** Items moved to the Trash (or that would be, in a preview). */
  trashed: number;
  /** Missing or covered — nothing needed doing. */
  skipped: number;
  /** Blocked + genuine failures. */
  failed: number;
  /** Of `failed`, how many the safety guard refused. */
  blocked: number;
  /** Size of what went to the Trash. Space returns when the Trash is emptied. */
  freed_bytes: number;
  mole_output: string;
  /** One entry per requested item, in request order. */
  results: ItemResult[];
  warnings: string[];
}

/** One duplicate group as confirmed by the user. */
export interface DupRemoval {
  keep: string[];
  remove: string[];
}

// ── Apps and uninstalling ─────────────────────────────────────────────────────

export interface AppRow {
  path: string;
  name: string;
  bundle_id: string;
  version: string;
  size: number;
  last_opened: string | null;
  source: string;
  running: boolean;
  /** Why it cannot be uninstalled here. */
  locked: string | null;
}

/** One thing that belongs to an app, with the evidence for it. */
export interface AppItem {
  path: string;
  size: number;
  kind: "app" | "data" | "container" | "cache" | "settings" | "log" | "launch" | "helper" | "record";
  proof: "proven" | "likely" | "unsure";
  reason: string;
  ticked: boolean;
  needs_admin: boolean;
  /** macOS does not let DevDisk look inside, so the size is unknown. */
  hidden: boolean;
  caution?: string;
}

export interface AppPlan {
  app: AppRow;
  app_needs_admin: boolean;
  app_gone: boolean;
  finder_first: string | null;
  own_uninstaller: string | null;
  notes: string[];
  items: AppItem[];
  /** Found, but belonging to something else as well. Never offered. */
  kept: { path: string; reason: string }[];
}

export interface UninstallStep {
  id: "quit" | "admin" | "app" | "files";
  state: "running" | "done" | "failed";
  text: string;
}

// ── Startup and permissions ───────────────────────────────────────────────────

export interface StartupItem {
  id: string;
  name: string;
  maker: string;
  kind: "login" | "agent" | "daemon" | "app_part" | "cron" | "extension";
  on: boolean;
  running: boolean;
  scope: "you" | "everyone";
  path: string;
  program: string;
  when: string;
  app: string | null;
  can_switch: boolean;
  can_remove: boolean;
  needs_admin: boolean;
  /** Set for jobs made in DevDisk, which can be edited. */
  job: StartupJob | null;
  problem: string | null;
  locked: string | null;
}

/** `complete`: macOS's own records are in it, which need a password. */
export interface StartupList { items: StartupItem[]; warnings: string[]; complete: boolean }

export interface StartupJob {
  id: string | null;
  name: string;
  command: string;
  every_minutes: number;
  at_login: boolean;
}

export interface Permission {
  service: string;
  label: string;
  state: "allowed" | "denied" | "limited" | "asks";
  why: string | null;
  can_reset: boolean;
}

export interface AppPermissions { name: string; bundle_id: string; path: string | null; permissions: Permission[] }

export interface PermissionList { apps: AppPermissions[]; system_read: boolean; user_read: boolean }

// ── Menu bar ──────────────────────────────────────────────────────────────────

/** The last look for junk DevDisk took by itself. `at` in unix seconds. */
export interface BackgroundCheck { at: number; bytes: number }
export interface BackgroundState { last: BackgroundCheck | null; checking: boolean }

// ── Restore log ───────────────────────────────────────────────────────────────

export interface RestoreActions {
  removed: number;
  trashed: number;
  skipped: number;
  failed: number;
  rebuilt: number;
  other: number;
}

export interface LoggedPath {
  path: string;
  size: number;
  trash?: string;
  /** It is still in the Trash and its old place is free. */
  restorable: boolean;
}

export interface RestoreEntry {
  command: string;
  started_at: string;
  ended_at: string;
  size: string;
  operation_count: number;
  actions: RestoreActions;
  /** "devdisk" | "mole" */
  source: string;
  /** What was moved to the Trash (DevDisk sessions only). */
  paths: LoggedPath[];
}

// ── System scan ───────────────────────────────────────────────────────────────

export interface CleanableEntry {
  id: string;
  path: string;
  label: string;
  size: number;
  last_modified?: string;
  /** Present when removing this is not freely reversible. Never pre-select. */
  caution?: string;
  /** Why this should wait: something is using it right now. */
  in_use?: string;
}

/** One connected drive: what was found there, or why it was left alone. */
export interface DriveReport {
  volume: VolumeInfo;
  caches: CleanableEntry[];
  installers: CleanableEntry[];
  partial_downloads: CleanableEntry[];
  temp_files: CleanableEntry[];
  trash_size: number;
  total: number;
}

export interface DrivesScanResult {
  drives: DriveReport[];
  total: number;
}

/** A task only an administrator can run. Chosen by id, never by path. */
export interface AdminTask {
  id: string;
  name: string;
  desc: string;
  kind: "clean" | "repair";
  caution?: string | null;
  items: { path: string; size: number }[];
  size: number;
}

export interface SystemScanResult {
  crash_reports: CleanableEntry[];
  system_logs: CleanableEntry[];
  app_caches: CleanableEntry[];
  ios_backups: CleanableEntry[];
  temp_files: CleanableEntry[];
  total: number;
}

// ── User scan ─────────────────────────────────────────────────────────────────

export type FileType = "video" | "image" | "archive" | "document" | "app" | "vm" | "other";

export interface LargeFileEntry {
  path: string;
  name: string;
  size: number;
  file_type: FileType;
  last_modified?: string;
  last_accessed?: string;
  /** Present when the file belongs to an app's private data. */
  caution?: string;
}

export interface UserScanResult {
  downloads: LargeFileEntry[];
  /** Installer files (.dmg/.pkg/.iso/.xip) — mole's `installer` feature */
  installers: LargeFileEntry[];
  browser_caches: CleanableEntry[];
  mail_downloads: CleanableEntry[];
  ios_photo_cache: CleanableEntry[];
  trash_size: number;
  total: number;
}

// ── Large files ───────────────────────────────────────────────────────────────

export interface LargeFilesScanResult {
  files: LargeFileEntry[];
  total_size: number;
  min_size_mb: number;
  root: string;
}

// ── Duplicates ────────────────────────────────────────────────────────────────

export interface DuplicateGroup {
  hash: string;
  name: string;
  size_each: number;
  count: number;
  /** Space that removing every removable extra copy would free. */
  total_waste: number;
  paths: string[];
  copies: DupCopy[];
}

export type DupArea = "user" | "hidden" | "library" | "package" | "cloud";

export interface DupCopy {
  path: string;
  area: DupArea;
  /** Set = shown for reference only; DevDisk will not remove it. */
  locked?: string;
  /** Set = removable, but never selected automatically. */
  caution?: string;
}

export interface DuplicateScanResult {
  groups: DuplicateGroup[];
  total_waste: number;
  files_scanned: number;
  root: string;
  /** Groups found only in protected places — nothing in them can be removed. */
  protected_only_groups: number;
}

// ── Disk tree ─────────────────────────────────────────────────────────────────

export interface DiskTreeNode {
  name: string;
  path: string;
  size: number;
  is_dir: boolean;
  children: DiskTreeNode[];
}

// ── System stats ──────────────────────────────────────────────────────────────

export interface MemoryInfo {
  total: number;
  used: number;
  free: number;
  available: number;
  used_percent: number;
}

export interface SystemStats {
  memory: MemoryInfo;
  cpu_usage: number;
  volumes: VolumeInfo[];
}

// ── Health ────────────────────────────────────────────────────────────────────

export interface HealthInfo {
  health_score: number;
  health_msg: string;
  uptime: string;
  trash_size: number;
  swap_used: number;
  swap_total: number;
}

// ── Settings ──────────────────────────────────────────────────────────────────

export interface Settings {
  confidence_threshold: number;
  /** The Assistant may ask the model what an unclear message means */
  assistant_uses_ai: boolean;
  ai_mode: "off" | "managed" | "remote";
  litellm_url: string;
  /** As LiteLLM names it: provider/model */
  ai_model: string;
  empty_trash_after_clean: boolean;
  large_file_min_mb: number;
  scan_root: string;
  /** Warn when a drive is fuller than this % (0 = off) */
  disk_alert_percent: number;
  keep_in_menu_bar: boolean;
  open_at_login: boolean;
  menu_bar_text: "free" | "none";
  background_check: "off" | "daily" | "weekly";
  junk_alert_gb: number;
  update_check: "off" | "daily" | "weekly";
  auto_update: "off" | "security" | "matters";
  /** The user's own choice per program */
  update_rules: Record<string, "always" | "never">;
  theme: "auto" | "light" | "dark";
}

/** What DevDisk itself has been allowed. */
export interface AccessState { installed: boolean; login_item: boolean; full_disk_access: boolean }

export interface UpdateRow {
  id: string;
  source: "formula" | "cask" | "app" | "appstore" | "npm" | "pnpm" | "macos";
  name: string;
  title: string;
  from: string;
  to: string;
  asked_for: boolean;
  updates_itself: boolean;
  homepage: string;
  app: string | null;
  /** auto · waits (auto, not now) · you · never · elsewhere */
  state: "auto" | "waits" | "you" | "never" | "elsewhere";
  why: string;
  jump: "small" | "medium" | "big";
}
export interface UpdateDone { at: number; title: string; from: string; to: string; ok: boolean; by_itself: boolean; message: string }
export interface UpdatesState {
  /** Unix seconds; 0 = never */
  checked: number;
  rows: UpdateRow[];
  notes: string[];
  done: UpdateDone[];
  busy: "" | "checking" | "installing";
}
/** One thing an update changes: itself or what comes along. */
export interface UpdateTouched { name: string; from: string; to: string; busy: string | null; server: boolean }

export interface AiProvider {
  id: string;
  name: string;
  kind: "key" | "login" | "local" | "endpoint";
  /** A model to start with, or the usual address. */
  hint: string;
  base: string;
  connected: boolean;
}

export interface AiStatus {
  installed: boolean;
  version: string;
  pinned_version: string;
  running: boolean;
  can_install: boolean;
  remote_key: boolean;
  providers: AiProvider[];
}

export interface AiTestResult { ok: boolean; detail: string; seconds: number }

// ── Full status (mole-style dashboard) ────────────────────────────────────────

export interface FullStatus {
  health_score: number;
  health_msg: string;
  uptime: string;
  procs: number;
  hardware: { model: string; cpu_model: string; total_ram: string; os_version: string };
  cpu: { usage: number; per_core: number[]; load1: number; core_count: number };
  gpu_name: string;
  gpu_usage: number; // -1 = unavailable
  memory: {
    used: number; total: number; used_percent: number;
    swap_used: number; swap_total: number; pressure: string;
  };
  thermal: { cpu_temp: number; gpu_temp: number; fan_speed: number; fan_count: number };
  disks: VolumeInfo[];
  network: { name: string; rx_rate_mbs: number; tx_rate_mbs: number }[];
  top_processes: { pid: number; name: string; cpu: number; memory_bytes: number }[];
  trash_size: number;
  /** Purgeable storage (Finder free − filesystem free), bytes */
  purgeable: number;
  /** Apple Neural Engine power draw, watts (-1 = unavailable) */
  ane_power_w: number;
  cpu_power_w: number;
  gpu_power_w: number;
  sys_power_w: number;
  /** "macmon+smc" | "smc" | "" — which sensor sources delivered data */
  sensors_source: string;
}

/** Live fan state — sudoless SMC read. */
export interface FanState {
  count: number;
  actual_rpm: number;
  min_rpm: number;
  max_rpm: number;
  /** true = forced target (F0Md=1), false = macOS-managed */
  forced: boolean;
  load_percent: number;
}

/** One-shot sensor sample (admin-authorized powermetrics fallback). */
export interface SensorPatch {
  cpu_temp: number;
  gpu_temp: number;
  fan_count: number;
  fan_rpm: number;
  ane_power_w: number;
  cpu_power_w: number;
  gpu_power_w: number;
  sys_power_w: number;
  source: string;
}

// ── Dev tool caches ───────────────────────────────────────────────────────────

export interface ToolCache {
  id: string;
  name: string;
  icon: string;
  installed: boolean;
  cache_path: string;
  cache_size: number;
  /** "command" = official CLI clean · "trash" = move dir to Trash */
  method: string;
  action_label: string;
  /** Present when the flush removes more than a rebuildable cache. */
  caution?: string | null;
  in_use?: string | null;
}

export interface FlushResult {
  id: string;
  ok: boolean;
  dry_run: boolean;
  /** null = the tool did not say and it cannot be measured */
  freed_bytes: number | null;
  /** Moved to the Trash: freed only once the Trash is emptied */
  trashed_bytes: number;
  output: string;
}

// ── Setup ─────────────────────────────────────────────────────────────────────

export interface SetupStatus {
  homebrew_installed: boolean;
  homebrew_path: string;
  mole_installed: boolean;
  mole_path: string;
  mole_version: string;
  full_disk_access: boolean;
  all_ready: boolean;
}
