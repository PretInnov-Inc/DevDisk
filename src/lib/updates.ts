// Words and small rules shared by the Updates page, Settings and the menu bar.

import type { Settings, UpdateRow } from "./types";

export const AUTO_OPTIONS: [Settings["auto_update"], string][] = [["off", "Nothing"], ["security", "Security"], ["matters", "What matters"]];

export const AUTO_TEXT: Record<Settings["auto_update"], string> = {
  off: "DevDisk only tells you what is new.",
  security: "Browsers, encryption, and what reads files from the internet.",
  matters: "Security, plus the tools you installed yourself. Never databases, big version steps, or anything that is running.",
};

export const SOURCE: Record<UpdateRow["source"], string> = {
  formula: "Homebrew", cask: "Homebrew", app: "installed yourself", appstore: "App Store", npm: "npm", pnpm: "pnpm", macos: "Apple",
};

/** A part of other programs is updated along with them; it needs nobody. */
export const isPart = (r: UpdateRow) => r.state === "you" && !r.asked_for;

/** Worth the user's attention. */
export const needsYou = (r: UpdateRow) => (r.state === "you" && r.asked_for) || (r.state === "elsewhere" && !r.updates_itself);
