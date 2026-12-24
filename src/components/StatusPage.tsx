/// Status — live numbers for this Mac. Reads only while someone is looking.

import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../lib/api";
import { fmt, rate } from "../lib/format";
import type { FanState, FullStatus } from "../lib/types";
import { Loading, Meter, Notice, PageHead, Segments } from "./ui";

type FanMode = "auto" | "cool" | "max";

/** Run now and every `ms`, but not while the window is hidden. */
function usePolling(run: () => void, ms: number) {
  const latest = useRef(run);
  latest.current = run;
  useEffect(() => {
    const tick = () => { if (!document.hidden) latest.current(); };
    tick();
    const t = window.setInterval(tick, ms);
    document.addEventListener("visibilitychange", tick);
    return () => { window.clearInterval(t); document.removeEventListener("visibilitychange", tick); };
  }, [ms]);
}

function Fan({ onSay }: { onSay: (text: string) => void }) {
  const [fan, setFan] = useState<FanState | null>(null);
  const [busy, setBusy] = useState(false);
  const [none, setNone] = useState(false);
  const read = () => { if (!none) api.getFanState().then(setFan).catch(() => setNone(true)); };
  usePolling(read, 5000);
  if (none || !fan) return null;
  // What the hardware says, not what was clicked last.
  const mode: FanMode = !fan.forced ? "auto" : fan.load_percent >= 90 ? "max" : "cool";

  async function set(m: FanMode) {
    if (busy || m === mode) return;
    setBusy(true);
    try {
      await api.setFanMode(m);
      window.setTimeout(read, 2000); // it takes a few seconds to change speed
      window.setTimeout(read, 6000);
    } catch (e) { if (!String(e).includes("cancelled")) onSay(String(e)); }
    setBusy(false);
  }
  return (
    <div className="set"><div className="set-row">
      <div><strong>Fan, {Math.round(fan.actual_rpm).toLocaleString()} rpm</strong>
        <span>{busy ? "Waiting for the password." : mode === "auto" ? "macOS sets the speed." : "Goes back to automatic when DevDisk quits."}</span></div>
      <Segments label="Fan" value={mode} onChange={(m) => void set(m)} options={[["auto", "Automatic"], ["cool", "Cool"], ["max", "Full speed"]]} />
    </div></div>
  );
}

function Tile({ title, value, unit, children }: { title: string; value: ReactNode; unit?: string; children?: ReactNode }) {
  return <section className="tile"><h2>{title}</h2><strong className="big">{value}{unit && <small> {unit}</small>}</strong>{children}</section>;
}

export function StatusPage() {
  const [st, setSt] = useState<FullStatus | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState<"" | "sample" | "install">("");
  const reading = useRef(false);

  async function read() {
    if (reading.current) return; // the previous one is still on its way
    reading.current = true;
    try { setSt(await api.getFullStatus()); setError(""); } catch (e) { setError(String(e)); }
    reading.current = false;
  }
  usePolling(() => void read(), 10_000);

  async function sample() {
    setBusy("sample");
    try {
      const p = await api.authorizeSensors();
      const or = (a: number, b: number) => (a >= 0 ? a : b);
      setSt((s) => s && {
        ...s, ane_power_w: p.ane_power_w, cpu_power_w: or(p.cpu_power_w, s.cpu_power_w), gpu_power_w: or(p.gpu_power_w, s.gpu_power_w), sys_power_w: or(p.sys_power_w, s.sys_power_w),
        thermal: { ...s.thermal, fan_count: p.fan_count || s.thermal.fan_count, fan_speed: p.fan_rpm > 0 ? p.fan_rpm : s.thermal.fan_speed }, sensors_source: p.source,
      });
    } catch (e) { if (!String(e).includes("cancelled")) setError(String(e)); }
    setBusy("");
  }
  async function install() {
    setBusy("install");
    try { await api.installMacmon(); await read(); } catch (e) { setError(String(e)); }
    setBusy("");
  }

  if (!st) return (
    <><PageHead title="Status" />{error ? <Notice kind="bad" action={<button className="link" onClick={() => void read()}>Try again</button>}>{error}</Notice> : <Loading>Reading this Mac</Loading>}</>
  );
  const disk = st.disks.find((d) => d.mount === "/") ?? st.disks[0];
  const rx = st.network.reduce((s, n) => s + n.rx_rate_mbs, 0);
  const tx = st.network.reduce((s, n) => s + n.tx_rate_mbs, 0);
  const watts = (w: number) => (w >= 0 ? `${w.toFixed(1)} watts` : "");
  return (
    <>
      <PageHead title="Status" sub={`${st.hardware.model}, ${st.hardware.cpu_model}, ${st.hardware.total_ram}, ${st.hardware.os_version}. Running for ${st.uptime}.`} />
      {error && <Notice kind="bad">{error}</Notice>}
      <div className="tiles">
        <Tile title="Health" value={st.health_score}><Meter value={st.health_score} tone={st.health_score < 60 ? "var(--red)" : "var(--mint)"} /><span className="dim">{st.health_msg || "All good"}</span></Tile>
        <Tile title="Processor" value={st.cpu.usage.toFixed(0)} unit="%">
          <div className="cores" aria-hidden="true">{st.cpu.per_core.map((c, i) => <div key={i} title={`Core ${i + 1}: ${c.toFixed(0)}%`}><i style={{ height: `${Math.max(Math.min(c, 100), 3)}%`, background: c > 85 ? "var(--red)" : c > 60 ? "var(--ember)" : undefined }} /></div>)}</div>
          <span className="dim">{watts(st.cpu_power_w) || `Load ${st.cpu.load1.toFixed(1)} on ${st.cpu.core_count} cores`}</span>
        </Tile>
        <Tile title="Graphics" value={st.gpu_usage >= 0 ? st.gpu_usage.toFixed(0) : "Unknown"} unit={st.gpu_usage >= 0 ? "%" : undefined}>
          {st.gpu_usage >= 0 && <Meter value={st.gpu_usage} />}<span className="dim">{watts(st.gpu_power_w) || st.gpu_name}</span></Tile>
        <Tile title="Memory" value={st.memory.used_percent.toFixed(0)} unit="%"><Meter value={st.memory.used_percent} /><span className="dim">{fmt(st.memory.used)} used, {fmt(st.memory.swap_used)} swapped</span></Tile>
        {disk && <Tile title="Startup disk" value={fmt(disk.free)} unit="free"><Meter value={disk.used_percent} /><span className="dim">{st.purgeable > 0 ? `macOS can clear ${fmt(st.purgeable)} by itself` : `of ${fmt(disk.total)}`}</span></Tile>}
        <Tile title="Network" value={rate(rx + tx)}><span className="dim">{rate(rx)} in, {rate(tx)} out</span></Tile>
        <Tile title="Temperature" value={st.thermal.cpu_temp > 0 ? `${st.thermal.cpu_temp.toFixed(0)}°` : "Unknown"}>
          {st.thermal.cpu_temp > 0 && <Meter value={(st.thermal.cpu_temp / 110) * 100} />}<span className="dim">{st.thermal.gpu_temp > 0 ? `Graphics ${st.thermal.gpu_temp.toFixed(0)}°` : "Needs a sensor source"}</span></Tile>
        <Tile title="Neural Engine" value={st.ane_power_w < 0 ? "Unknown" : st.ane_power_w < 0.01 ? "Idle" : st.ane_power_w.toFixed(2)} unit={st.ane_power_w >= 0.01 ? "watts" : undefined}>
          <span className="dim">{st.sys_power_w >= 0 ? `Whole Mac ${watts(st.sys_power_w)}` : "Needs a sensor source"}</span></Tile>
      </div>
      {(st.thermal.cpu_temp <= 0 || st.ane_power_w < 0) && (
        <Notice action={<><button className="link" disabled={!!busy} onClick={() => void install()}>{busy === "install" ? "Installing…" : "Install macmon"}</button><button className="link" disabled={!!busy} onClick={() => void sample()}>{busy === "sample" ? "Waiting…" : "Read once"}</button></>}>
          Some sensors need a helper. macmon, from Homebrew, reads them all the time. “Read once” asks for an administrator password.
        </Notice>
      )}
      <Fan onSay={setError} />
      <h2 className="set-title">Busiest programs</h2>
      <div className="panel-list">
        <table className="table">
          <thead><tr><th>Name</th><th className="num">Processor</th><th className="num">Memory</th><th className="num">Process</th></tr></thead>
          <tbody>{st.top_processes.map((p) => <tr key={p.pid}><td>{p.name}</td><td className="num">{p.cpu.toFixed(1)}%</td><td className="num">{fmt(p.memory_bytes)}</td><td className="num dim">{p.pid}</td></tr>)}</tbody>
        </table>
      </div>
    </>
  );
}
