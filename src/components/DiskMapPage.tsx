/// Disk map — which folders take the space, as rings, tiles or a list.

import { useMemo, useRef, useState } from "react";
import { api } from "../lib/api";
import { useFinder } from "../lib/finder";
import { count, fmt, shortPath } from "../lib/format";
import type { DiskTreeNode } from "../lib/types";
import { trashedIds, useCleaner } from "./Dialogs";
import { Icon } from "./Icon";
import { FileTools } from "./LargeFilesPage";
import { RootPicker } from "./RootPicker";
import { ScanProgress } from "./ScanProgress";
import { ActionBar, Check, CleanPair, Empty, Loading, Meter, Notice, PageHead, Segments } from "./ui";

const COLORS = ["var(--sky)", "var(--ember)", "var(--mint)", "var(--iris)", "var(--rose)", "var(--slate)"];
const color = (i: number) => COLORS[i % COLORS.length];
const openFile = (n: DiskTreeNode) => { api.openInFinder(n.path).catch(() => {}); };

// ── Tiles ────────────────────────────────────────────────────────────────────

interface Tile { node: DiskTreeNode; x: number; y: number; w: number; h: number }

/**
 * Squarified treemap: fill the shorter side row by row, adding to a row while
 * its tiles get squarer. Everything in percent of the container, whose shape
 * is `aspect` (width / height).
 */
export function layout(nodes: DiskTreeNode[], aspect: number): Tile[] {
  const total = nodes.reduce((s, n) => s + n.size, 0);
  if (total <= 0) return [];
  const tiles: Tile[] = [];
  let x = 0, y = 0, w = aspect, h = 1;
  const scale = aspect / total; // area per byte
  let rest = [...nodes].sort((a, b) => b.size - a.size);
  while (rest.length > 0) {
    const side = Math.min(w, h);
    const worst = (row: DiskTreeNode[]) => {
      const area = row.reduce((s, n) => s + n.size, 0) * scale;
      const thick = area / side;
      return Math.max(...row.map((n) => { const len = (n.size * scale) / thick; return Math.max(len / thick, thick / len); }));
    };
    let n = 1;
    while (n < rest.length && worst(rest.slice(0, n + 1)) <= worst(rest.slice(0, n))) n++;
    const row = rest.slice(0, n);
    const thick = (row.reduce((s, r) => s + r.size, 0) * scale) / side;
    let along = 0;
    for (const node of row) {
      const len = (node.size * scale) / thick;
      tiles.push(w >= h
        ? { node, x, y: y + along, w: thick, h: len }
        : { node, x: x + along, y, w: len, h: thick });
      along += len;
    }
    if (w >= h) { x += thick; w -= thick; } else { y += thick; h -= thick; }
    rest = rest.slice(n);
  }
  return tiles;
}

const ASPECT = 2;

function Tiles({ node, onDrill }: { node: DiskTreeNode; onDrill: (n: DiskTreeNode) => void }) {
  const total = node.children.reduce((s, c) => s + c.size, 0) || 1;
  const big = node.children.filter((c) => c.size / total >= 0.005);
  const small = node.children.length - big.length;
  return (
    <>
      <div className="treemap" style={{ aspectRatio: ASPECT }}>
        {layout(big, ASPECT).map(({ node: c, x, y, w, h }, i) => (
          <button key={c.path} type="button" title={`${c.name}\n${fmt(c.size)}`} aria-label={`${c.name}, ${fmt(c.size)}`}
            style={{ left: `${(x / ASPECT) * 100}%`, top: `${y * 100}%`, width: `${(w / ASPECT) * 100}%`, height: `${h * 100}%`, background: color(i) }}
            onClick={() => (c.is_dir ? onDrill(c) : openFile(c))}>
            {w > 0.14 && h > 0.09 && <b>{c.name}</b>}
            {w > 0.14 && h > 0.17 && <span>{fmt(c.size)}</span>}
          </button>
        ))}
      </div>
      {small > 0 && <p className="dim" style={{ marginTop: 10 }}>{count(small, "smaller item")} not drawn. The list shows them all.</p>}
    </>
  );
}

// ── Rings ────────────────────────────────────────────────────────────────────

const TAU = Math.PI * 2;

function arcPath(cx: number, cy: number, r0: number, r1: number, a0: number, a1: number): string {
  // Clamp to avoid full-circle arc rendering glitches
  if (a1 - a0 >= TAU - 0.0001) a1 = a0 + TAU - 0.0001;
  const large = a1 - a0 > Math.PI ? 1 : 0;
  const x0o = cx + r1 * Math.cos(a0), y0o = cy + r1 * Math.sin(a0);
  const x1o = cx + r1 * Math.cos(a1), y1o = cy + r1 * Math.sin(a1);
  const x0i = cx + r0 * Math.cos(a1), y0i = cy + r0 * Math.sin(a1);
  const x1i = cx + r0 * Math.cos(a0), y1i = cy + r0 * Math.sin(a0);
  return [
    `M ${x0o} ${y0o}`,
    `A ${r1} ${r1} 0 ${large} 1 ${x1o} ${y1o}`,
    `L ${x0i} ${y0i}`,
    `A ${r0} ${r0} 0 ${large} 0 ${x1i} ${y1i}`,
    "Z",
  ].join(" ");
}

function Rings({ node, onDrill }: { node: DiskTreeNode; onDrill: (n: DiskTreeNode) => void }) {
  const [hover, setHover] = useState<DiskTreeNode | null>(null);
  const c = 220;
  const total = node.children.reduce((s, k) => s + k.size, 0) || 1;
  let angle = -Math.PI / 2; // 12 o'clock
  const inner = node.children.flatMap((n, i) => {
    const span = (n.size / total) * TAU, a0 = angle;
    angle += span;
    return span > 0.008 ? [{ n, a0, a1: a0 + span, i }] : [];
  });
  const active = hover ?? node;
  const arc = (n: DiskTreeNode, key: string, d: string, fill: string, soft: boolean) => (
    <path key={key} d={d} fill={fill} opacity={hover && hover !== n ? 0.35 : soft ? 0.6 : 1}
      onMouseEnter={() => setHover(n)} onMouseLeave={() => setHover(null)} onClick={() => (n.is_dir ? onDrill(n) : openFile(n))}>
      <title>{`${n.name}, ${fmt(n.size)}`}</title>
    </path>
  );
  return (
    <div className="sun">
      <svg viewBox="0 0 440 440" width="440" height="440" style={{ maxWidth: "100%" }} role="img" aria-label={`${node.name}: ${fmt(node.size)}`}>
        {inner.flatMap((s) => {
          // What a folder holds beyond the listed children stays unpainted.
          let a = s.a0;
          return s.n.children.flatMap((k, i) => {
            const span = Math.min((s.n.size > 0 ? k.size / s.n.size : 0) * (s.a1 - s.a0), s.a1 - a);
            const from = a;
            a += span;
            return span < 0.006 ? [] : [arc(k, `${k.path}${i}`, arcPath(c, c, 160, 212, from, from + span), color(s.i), true)];
          });
        })}
        {inner.map((s) => arc(s.n, s.n.path, arcPath(c, c, 92, 156, s.a0, s.a1), color(s.i), false))}
        <text x={c} y={c - 4} style={{ font: "600 15px var(--round)" }}>{(active.name || "/").slice(0, 18)}</text>
        <text x={c} y={c + 24} style={{ font: "700 24px var(--round)" }}>{fmt(active.size)}</text>
      </svg>
      <ul className="found">
        {inner.slice(0, 13).map((s) => (
          <li key={s.n.path}><button className="found-row" style={{ width: "100%" }} onMouseEnter={() => setHover(s.n)} onMouseLeave={() => setHover(null)}
            onClick={() => (s.n.is_dir ? onDrill(s.n) : openFile(s.n))}><i style={{ background: color(s.i) }} /><span>{s.n.name}</span><span>{fmt(s.n.size)}</span></button></li>
        ))}
      </ul>
    </div>
  );
}

// ── Page ─────────────────────────────────────────────────────────────────────

export function DiskMapPage() {
  const [view, setView] = useState<"rings" | "tiles" | "list">("rings");
  const [trail, setTrail] = useState<DiskTreeNode[]>([]);
  const [checked, setChecked] = useState<Record<string, number>>({});
  const [drilling, setDrilling] = useState(false);
  const [note, setNote] = useState("");
  const treeRoot = useRef("");
  const f = useFinder<DiskTreeNode>("disk-space", async (root) => {
    setTrail([]); setNote("");
    // a selection made in one tree must not silently carry into another
    if (root !== treeRoot.current) setChecked({});
    treeRoot.current = root;
    const node = await api.getDiskTree(root, 3);
    setTrail([node]);
    return node;
  });
  // What was blocked or failed stays ticked; sizes are measured again.
  const cleaner = useCleaner((report) => {
    const gone = trashedIds(report);
    if (gone.size === 0) return;
    setChecked((p) => Object.fromEntries(Object.entries(p).filter(([path]) => !gone.has(path))));
    void f.scan(treeRoot.current);
  });

  async function drill(node: DiskTreeNode) {
    setNote("");
    if (node.children.length > 0) { setTrail((p) => [...p, node]); return; }
    // The tree is only read a few levels deep: fetch the next ones here.
    setDrilling(true);
    try { const fresh = await api.getDiskTree(node.path, 3); setTrail((p) => [...p, fresh]); }
    catch (e) { setNote(`${node.name} could not be opened: ${e}`); }
    finally { setDrilling(false); }
  }

  const here = trail[trail.length - 1];
  const node = useMemo(() => here && { ...here, children: [...here.children].sort((a, b) => b.size - a.size) }, [here]);
  const paths = Object.keys(checked);
  const total = Object.values(checked).reduce((s, v) => s + v, 0);

  return (
    <>
      <PageHead title="Disk map" sub="See what takes the space, folder by folder. Tick things in the list to remove them.">
        <Segments label="View" value={view} onChange={setView} options={[["rings", "Rings"], ["tiles", "Tiles"], ["list", "List"]]} />
        <button className="btn primary" disabled={f.state === "scanning"} onClick={() => void f.scan()}>{node ? "Measure again" : "Measure"}</button>
      </PageHead>
      <RootPicker value={f.root} onChange={f.setRoot} onScan={(r) => void f.scan(r)} scanning={f.state === "scanning"} />

      {f.state === "scanning" && <ScanProgress kind="tree" title="Measuring folders" />}
      {f.state === "error" && <Notice kind="bad" action={<button className="link" onClick={() => void f.scan()}>Try again</button>}>{f.error}</Notice>}
      {note && <Notice kind="warn">{note}</Notice>}
      {f.state === "idle" && <Empty icon="map" title="Which place should be measured?">Choose a drive above, or type a folder.</Empty>}

      {f.state === "done" && node && (
        <>
          <nav className="crumbs" aria-label="Folder">
            {trail.map((n, i) => (
              <span key={n.path}>{i > 0 && <Icon name="chevron" size={12} />}<button onClick={() => setTrail((p) => p.slice(0, i + 1))}>{n.name || shortPath(n.path)}</button></span>
            ))}
            <strong>{fmt(node.size)}</strong>
          </nav>
          {drilling ? <Loading>Measuring this folder</Loading>
            : node.children.length === 0 ? <Empty icon="folder" title="Nothing to show in this folder" />
            : view === "rings" ? <Rings node={node} onDrill={(n) => void drill(n)} />
            : view === "tiles" ? <Tiles node={node} onDrill={(n) => void drill(n)} />
            : (
              <ul className="panel-list">
                {node.children.map((c) => (
                  <li key={c.path} className="row">
                    <Check on={checked[c.path] !== undefined} label={c.name} onChange={(on) => setChecked((p) => { const n = { ...p }; if (on) n[c.path] = c.size; else delete n[c.path]; return n; })} />
                    <Icon name={c.is_dir ? "folder" : "file"} className="dim" />
                    <div className="row-main"><button className="row-name" onClick={() => (c.is_dir ? void drill(c) : openFile(c))}>{c.name}</button></div>
                    <div className="bar-cell"><Meter value={(c.size / (node.size || 1)) * 100} tone="var(--sky)" /></div>
                    <span className="row-size">{fmt(c.size)}</span>
                    <FileTools path={c.path} look={!c.is_dir} />
                  </li>
                ))}
              </ul>
            )}
          {paths.length > 0 && (
            <ActionBar count={`${count(paths.length, "item")} ticked`} note="Also those in other folders.">
              <button className="link" onClick={() => setChecked({})}>Untick all</button>
              <CleanPair verb="Move to Trash" bytes={total} busy={cleaner.busy} onRun={(dry) => cleaner.start(paths.map((p) => ({ id: p, path: p, size: checked[p] })), dry)} />
            </ActionBar>
          )}
        </>
      )}
      {cleaner.dialogs}
    </>
  );
}
