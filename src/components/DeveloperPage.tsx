/// Developer — package manager caches, build output and toolchains on every drive.

import { useEffect, useState } from "react";
import { timeAgo } from "../lib/format";
import { DEVELOPER_PARTS, useScans } from "../lib/scans";
import { loadSettings } from "../lib/settings";
import { JunkActionBar, JunkSections } from "./JunkList";
import { ScanProgress } from "./ScanProgress";
import { Empty, Notice, PageHead } from "./ui";

export function DeveloperPage() {
  const { data, running, errors, scannedAt, scan, sections, ai, reviewWithAi, skipAi } = useScans();
  const [aiOn, setAiOn] = useState(false);
  const measuring = running.has("inventory");
  const have = data.tools || data.inventory;
  const start = <button className="btn primary" onClick={() => void scan(DEVELOPER_PARTS)}>Search all drives</button>;
  useEffect(() => { void loadSettings().then((s) => setAiOn(s.ai_mode !== "off" && !!s.ai_model)); }, []);

  return (
    <>
      <PageHead title="Developer" sub={measuring ? "The tool caches are listed. Projects are still being measured."
        : have ? `Tool caches, build folders and old toolchains. Checked ${timeAgo(scannedAt.inventory ?? scannedAt.tools).toLowerCase()}.` : "Tool caches, build folders and old toolchains."}>
        {aiOn && data.inventory && !measuring && (ai.state === "running"
          ? <button className="btn" onClick={skipAi}>Stop the AI review</button>
          : <button className="btn" title="Sends the names, sizes and paths in this list to the model chosen in Settings"
              onClick={() => void reviewWithAi()}>Review with AI</button>)}
        {have && <button className="btn" disabled={measuring} onClick={() => void scan(DEVELOPER_PARTS)}>Search again</button>}
      </PageHead>

      {ai.state === "running" && <Notice>The AI is reading the list. You can keep working.</Notice>}
      {ai.state === "error" && <Notice kind="warn">The AI did not answer, so DevDisk's own rules apply. {ai.error.slice(0, 200)}</Notice>}
      {ai.state === "done" && <Notice kind="good">{ai.verdicts.length} items were reviewed. DevDisk's own rules still decide what is ticked.</Notice>}
      {(["tools", "drives", "inventory"] as const).filter((p) => errors[p]).map((p) => (
        <Notice key={p} kind="warn">Part of the search failed: {errors[p]}</Notice>
      ))}
      {data.inventory?.warnings.map((w) => <Notice key={w} kind="warn">{w}</Notice>)}

      {measuring && <ScanProgress kind="inventory" title="Measuring projects and toolchains" hint="Every drive is searched. Large ones can take a few minutes." />}
      {!have && !measuring && !running.has("tools") && (
        <Empty icon="code" title="Find what your tools left behind" action={start}>
          Caches of npm, pip, Homebrew, Docker and Xcode, build folders and unused toolchains, on every connected drive. What is running now is left alone.
        </Empty>
      )}
      <JunkSections sections={sections.developer} />
      {have && !measuring && sections.developer.length === 0 && <Empty icon="check" title="Nothing to clean">No developer caches or build folders were found.</Empty>}
      {sections.developer.length > 0 && <JunkActionBar sections={sections.developer} />}
    </>
  );
}
