// Frontend settings cache — fetched once, refreshed on save.
// Pages read defaults (sizes, scan root) synchronously after load.

import { api } from "./api";
import type { Settings } from "./types";

export const DEFAULT_SETTINGS: Settings = {
  confidence_threshold: 0.8,
  assistant_uses_ai: false,
  ai_mode: "off",
  litellm_url: "",
  ai_model: "",
  empty_trash_after_clean: false,
  large_file_min_mb: 100,
  scan_root: "~",
  disk_alert_percent: 90,
  keep_in_menu_bar: true,
  open_at_login: true,
  menu_bar_text: "free",
  background_check: "daily",
  junk_alert_gb: 10,
  update_check: "daily",
  auto_update: "matters",
  update_rules: {},
  theme: "auto",
};

let cached: Settings = { ...DEFAULT_SETTINGS };
let loaded = false;

/** Light, dark, or whatever macOS uses. */
export function applyTheme(theme: Settings["theme"]): void {
  if (theme === "auto") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme;
}

export async function loadSettings(force = false): Promise<Settings> {
  if (loaded && !force) return cached;
  try {
    cached = await api.getSettings();
    loaded = true;
    applyTheme(cached.theme);
  } catch {
    /* backend unavailable — keep defaults */
  }
  return cached;
}

/** Synchronous access to the last-loaded settings (defaults until loaded). */
export function settings(): Settings {
  return cached;
}

export async function saveSettings(next: Settings): Promise<void> {
  await api.saveSettings(next);
  cached = next;
  loaded = true;
  applyTheme(next.theme);
}

/** Whether the user opted in to emptying the Trash after a live clean. */
export function wantsEmptyTrash(): boolean {
  return cached.empty_trash_after_clean;
}
