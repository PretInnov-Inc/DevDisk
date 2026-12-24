/// Small building blocks every page uses, so the pages look and act alike.

import { useEffect, useId, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../lib/api";
import { fmt } from "../lib/format";
import type { VolumeInfo } from "../lib/types";
import { Icon } from "./Icon";
import type { IconName } from "./Icon";

/** Title, one line of explanation, and what can be done on the page. */
export function PageHead({ title, sub, children }: { title: ReactNode; sub?: ReactNode; children?: ReactNode }) {
  return (
    <header className="head" data-tauri-drag-region>
      <div className="head-text" data-tauri-drag-region>
        <h1 data-tauri-drag-region>{title}</h1>
        {sub && <p data-tauri-drag-region>{sub}</p>}
      </div>
      {children && <div className="head-actions">{children}</div>}
    </header>
  );
}

export function Notice({ kind = "info", children, action }: { kind?: "info" | "warn" | "bad" | "good"; children: ReactNode; action?: ReactNode }) {
  const icon: IconName = kind === "good" ? "check" : kind === "info" ? "info" : "warning";
  return (
    <div className={`notice ${kind}`} role={kind === "bad" ? "alert" : undefined}>
      <Icon name={icon} size={16} />
      <div className="notice-text">{children}</div>
      {action}
    </div>
  );
}

export function Empty({ icon, title, children, action }: { icon: IconName; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="empty">
      <span className="empty-icon"><Icon name={icon} size={30} /></span>
      <h2>{title}</h2>
      {children && <p>{children}</p>}
      {action}
    </div>
  );
}

export function Spinner({ size = 16 }: { size?: number }) {
  return <span className="spinner" style={{ width: size, height: size }} aria-hidden="true" />;
}

export function Loading({ children }: { children: ReactNode }) {
  return <div className="loading" role="status"><Spinner size={22} /><span>{children}</span></div>;
}

export function Switch({ on, onChange, label, disabled }: { on: boolean; onChange: (on: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button type="button" role="switch" aria-checked={on} aria-label={label} className="switch" disabled={disabled}
      onClick={(e) => { e.stopPropagation(); onChange(!on); }}><span /></button>
  );
}

export function Check({ on, some, onChange, label, disabled }: {
  on: boolean; some?: boolean; onChange: (on: boolean) => void; label: string; disabled?: boolean;
}) {
  return (
    <input type="checkbox" className="check" checked={on} disabled={disabled} aria-label={label}
      ref={(el) => { if (el) el.indeterminate = !!some && !on; }}
      onClick={(e) => e.stopPropagation()} onChange={(e) => onChange(e.target.checked)} />
  );
}

export function Segments<T extends string>({ value, options, onChange, label }: {
  value: T; options: [T, string][]; onChange: (v: T) => void; label: string;
}) {
  return (
    <div className="segments" role="group" aria-label={label}>
      {options.map(([id, text]) => (
        <button key={id} type="button" aria-pressed={value === id} onClick={() => onChange(id)}>{text}</button>
      ))}
    </div>
  );
}

export function SearchField({ value, onChange, placeholder }: { value: string; onChange: (v: string) => void; placeholder: string }) {
  return (
    <label className="search">
      <Icon name="search" size={15} />
      <input type="search" value={value} placeholder={placeholder} aria-label={placeholder} onChange={(e) => onChange(e.target.value)} />
    </label>
  );
}

export function Meter({ value, tone }: { value: number; tone?: string }) {
  const v = Math.min(Math.max(value, 0), 100);
  return <div className="meter"><div style={{ width: `${v}%`, background: tone ?? (v > 90 ? "var(--red)" : v > 75 ? "var(--ember)" : "var(--sky)") }} /></div>;
}

export function Tag({ tone, children, title }: { tone?: "good" | "warn" | "bad" | "info"; children: ReactNode; title?: string }) {
  return <span className={`tag${tone ? ` ${tone}` : ""}`} title={title}>{children}</span>;
}

/** Fixed to the bottom of a page: what is chosen and what to do with it. */
export function ActionBar({ children, count, note }: { children: ReactNode; count: string; note?: ReactNode }) {
  return (
    <div className="bar">
      <div className="bar-text"><strong>{count}</strong>{note && <span>{note}</span>}</div>
      <div className="bar-actions">{children}</div>
    </div>
  );
}

/** Look first, or do it. Doing it always asks once more with the full list. */
export function CleanPair({ bytes, disabled, busy, verb, onRun }: {
  bytes: number; disabled?: boolean; busy?: boolean; verb: string; onRun: (dryRun: boolean) => void;
}) {
  return (
    <>
      <button className="btn" disabled={disabled || busy} onClick={() => onRun(true)}>Preview</button>
      <button className="btn primary" disabled={disabled || busy} onClick={() => onRun(false)}>
        {busy ? "Working…" : `${verb} ${bytes > 0 ? fmt(bytes) : ""}…`}
      </button>
    </>
  );
}

// ── App icons ────────────────────────────────────────────────────────────────

const icons = new Map<string, Promise<string | null>>();

export function AppIcon({ path, size = 32 }: { path: string | null; size?: number }) {
  const [src, setSrc] = useState<string | null>(null);
  useEffect(() => {
    if (!path) { setSrc(null); return; }
    let on = true;
    if (!icons.has(path)) icons.set(path, api.appIcon(path).catch(() => null));
    icons.get(path)!.then((s) => { if (on) setSrc(s); });
    return () => { on = false; };
  }, [path]);
  return src
    ? <img className="app-icon" src={src} width={size} height={size} alt="" />
    : <span className="app-icon blank" style={{ width: size, height: size }}><Icon name="apps" size={size * 0.55} /></span>;
}

// ── The vessel ───────────────────────────────────────────────────────────────

export interface Layer { label: string; bytes: number; color: string; loose?: boolean }

/**
 * A drive as a container: everything on it at the bottom, what was found on
 * top of that in layers, the free space above. Layers get a minimum height,
 * or a gigabyte on a two-terabyte drive could not be seen at all.
 */
export function Vessel({ volume, layers = [], height = 220, width }: { volume: VolumeInfo; layers?: Layer[]; height?: number; width?: number }) {
  const id = useId();
  const used = Math.max(volume.total - volume.free, 0);
  const inner = height - 12;
  const px = (b: number) => (volume.total > 0 ? (b / volume.total) * inner : 0);
  const shown = layers.filter((l) => l.bytes > 0).map((l) => ({ ...l, h: Math.max(px(l.bytes), 5) }));
  const over = shown.reduce((n, l) => n + l.h, 0);
  const rest = Math.max(Math.min(px(used), inner) - over, 4);
  const off = volume.role !== "startup" && volume.role !== "data" && volume.role !== "";
  return (
    <figure className={`vessel${off ? " off" : ""}`} style={width ? { width } : undefined}
      aria-label={`${volume.name}: ${fmt(volume.free)} free of ${fmt(volume.total)}`}>
      <div className="vessel-glass" style={{ height }}>
        <div className="vessel-fill">
          {[...shown].reverse().map((l) => (
            <div key={`${id}${l.label}`} className={`vessel-layer${l.loose ? " loose" : ""}`} style={{ height: l.h, background: l.color }}
              title={`${l.label}: ${fmt(l.bytes)}`} />
          ))}
          <div className={`vessel-rest${volume.used_percent > 90 && !off ? " full" : ""}`} style={{ height: rest }}
            title={`Everything else: ${fmt(Math.max(used - layers.reduce((n, l) => n + l.bytes, 0), 0))}`} />
        </div>
        {off && <span className="vessel-lock" title={volume.note}><Icon name="lock" size={16} /></span>}
      </div>
      <figcaption>
        <strong>{volume.name}</strong>
        <span>{fmt(volume.free)} free</span>
      </figcaption>
    </figure>
  );
}
