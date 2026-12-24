// What a typed message asks for — matched on this Mac, without any AI.
//
// Nothing here can remove anything: the most a message can do is open the
// same confirmation dialog a button opens. Refusals ("don't clean docker")
// are read first, so a sentence with "clean" in it is never taken for a yes.

export type Ability =
  | "deep" | "system" | "developer" | "drives" | "admin" | "large" | "duplicates"
  | "apps" | "space" | "trash" | "history" | "help";

/** One thing the user can name: whole sections, or words in names and paths. */
export interface Topic {
  id: string;
  label: string;
  scope: "system" | "developer";
  sections?: string[];
  words?: string[];
}

export type Intent =
  | { kind: "leave"; topics: Topic[]; all: boolean }
  | { kind: "preview" } | { kind: "clean" } | { kind: "decide" } | { kind: "rescan" }
  | { kind: "ability"; id: Ability; except: Topic[]; goal?: number }
  | { kind: "find"; topics: Topic[]; except: Topic[] }
  | { kind: "unknown" };

const t = (match: RegExp, id: string, label: string, scope: Topic["scope"], rest: Partial<Topic>) =>
  ({ match, topic: { id, label, scope, ...rest } as Topic });

const TOPICS = [
  t(/\bnode[_ ]?modules\b/, "node_modules", "node_modules", "developer", { words: ["node_modules"] }),
  t(/\b(venvs?|virtual ?envs?)\b/, "venv", "Python environments", "developer", { words: ["venv"] }),
  t(/\bnpm\b/, "npm", "npm", "developer", { words: ["npm"] }),
  t(/\bpnpm\b/, "pnpm", "pnpm", "developer", { words: ["pnpm"] }),
  t(/\byarn\b/, "yarn", "Yarn", "developer", { words: ["yarn"] }),
  t(/\bbun\b/, "bun", "Bun", "developer", { words: ["bun"] }),
  t(/\bpip\b/, "pip", "pip", "developer", { words: ["pip"] }),
  t(/\buv\b/, "uv", "uv", "developer", { words: ["uv"] }),
  t(/\bdocker\b/, "docker", "Docker", "developer", { words: ["docker"] }),
  t(/\b(home)?brew\b/, "homebrew", "Homebrew", "developer", { words: ["homebrew", "brew"] }),
  t(/\b(xcode|simulators?|derived ?data)\b/, "xcode", "Xcode", "developer", { sections: ["xcode"], words: ["xcode"] }),
  t(/\b(cargo|rust)\b/, "cargo", "Rust", "developer", { words: ["cargo", "rust", "rustup"] }),
  t(/\bgradle\b/, "gradle", "Gradle", "developer", { words: ["gradle"] }),
  t(/\b(cocoa ?)?pods\b/, "cocoapods", "CocoaPods", "developer", { words: ["cocoapods", "pods"] }),
  t(/\b(ai|ml|llm) models?\b|\bmodels\b|\bollama\b|\bhugging ?face\b/, "models", "AI models", "developer", { sections: ["models"] }),
  t(/\bbuild (folders?|files?|output)\b|\bprojects?\b/, "projects", "project build folders", "developer", { sections: ["projects"] }),
  t(/\b(left ?overs?|orphans?)\b/, "leftovers", "leftovers", "developer", { sections: ["leftovers"] }),
  t(/\bdownloads?\b/, "downloads", "downloads", "system", { sections: ["downloads", "mail", "drive-partial"] }),
  t(/\b(installers?|dmgs?|pkgs?)\b/, "installers", "installers", "system", { sections: ["installers", "drive-installers"] }),
  t(/\b(browsers?|chrome|safari|brave|firefox|edge)\b/, "browsers", "browser caches", "system", { sections: ["browsers"] }),
  t(/\b(iphone|ipad|ios|device) backups?\b/, "backups", "device backups", "system", { sections: ["backups"] }),
  t(/\bcrash(es)?\b/, "crash", "crash reports", "system", { sections: ["crash"] }),
  t(/\bapp logs?\b|(?<!system )\blogs\b/, "logs", "app logs", "system", { sections: ["logs"] }),
  t(/\b(temp|tmp|temporary)\b/, "temp", "temporary files", "system", { sections: ["temp", "drive-temp"] }),
];

const ABILITIES: [Ability, RegExp][] = [
  ["history", /\b(history|undo|put (it |them )?back|restore|recover|what (did|have) you (clean|delete|remove)|last clean)/],
  ["admin", /\b(admin(istrator)?|system logs?|core dumps?|snapshots?|dns|purge|(free|clear|release) (up )?(the )?(memory|ram)|root)\b/],
  ["trash", /\b(trash|bin)\b/],
  ["duplicates", /\b(duplicates?|identical|copies|same files?)\b/],
  ["large", /\b(large|big|bigger|biggest|huge|largest|old(est)?) (\w+ )?files?\b/],
  ["apps", /\b(uninstall|applications?|remove (an )?apps?)\b/],
  ["space", /\b(how (full|much)|space (left|used)|where (did|has|is) .*space|what.*(using|taking|eating)|disk (usage|space)|free space)\b/],
  ["drives", /\b((external|other|second|connected|all|every) (drives?|disks?|volumes?)|(drives|disks|volumes))\b/],
  ["developer", /\b(dev|developer|development|coding|package managers?|toolchains?|build caches?)\b/],
  ["system", /\b(system|user|mac ?os|app caches?)\b/],
  ["help", /\b(help|what can you|how do(es)? (this|it|you)|who are you)\b|^(hi|hello|hey)\b/],
  ["deep", /\b(deep|everything|all|full|whole|junk|caches?|clean|cleanup|free up|make (some )?(room|space)|scan|check|slow)\b/],
];

const REFUSE = /\b(don'?t|dont|do not|never|leave|keep|skip|ignore|without touching|not (clean|delete|remove|touch))\b/;
const EXCEPT = /\b(except( for)?|but not|but keep|but leave|other than|apart from|and keep|and leave)\b/;
const REMOVE = /\b(clean|delete|remove|touch|erase|empty|run|do)\b/;

const topicsIn = (text: string) => TOPICS.filter((x) => x.match.test(text)).map((x) => x.topic);

export function understand(message: string): Intent {
  const text = message.toLowerCase().replace(/[’‘]/g, "'").replace(/\s+/g, " ").trim();
  if (!text) return { kind: "unknown" };

  const cut = EXCEPT.exec(text);
  if (cut && cut.index > 0) {
    const main = understand(text.slice(0, cut.index));
    const except = topicsIn(text.slice(cut.index));
    if (except.length > 0) {
      if (main.kind === "ability" || main.kind === "find") return { ...main, except: [...main.except, ...except] };
      return { kind: "leave", topics: except, all: false };
    }
    // The exception was not understood. Doing the rest anyway would be a guess.
    return { kind: "unknown" };
  }

  if (REFUSE.test(text)) {
    const topics = topicsIn(text);
    if (topics.length > 0) return { kind: "leave", topics, all: false };
    if (/\b(anything|everything|nothing|all|yet|now|it|them)\b/.test(text) && REMOVE.test(text)) {
      return { kind: "leave", topics: [], all: true };
    }
    return { kind: "unknown" };
  }
  if (/^(no|nope|stop|cancel|wait|not now|later)\b/.test(text)) return { kind: "leave", topics: [], all: true };

  const bare = text.replace(/[.!?]+$/, "").replace(/^(please|ok(ay)?|yes|sure)[, ]+/, "").replace(/[, ]+please$/, "");
  if (/^((show |give )?(me )?(a )?preview|dry run|test run|preview (it|them|this))$/.test(bare)) return { kind: "preview" };
  if (/^(scan|check|look) again$|^re-?scan$/.test(bare)) return { kind: "rescan" };
  if (/^(ask me|go through (it|them)|one by one|decide|help me decide|review( them)?)$/.test(bare)) return { kind: "decide" };
  if (/^(yes|ok(ay)?|sure|go ahead|do it|(clean|delete|remove) (it|them|these|this|those|the (safe|selected|ticked)( ones| items)?))$/.test(bare)) {
    return { kind: "clean" };
  }

  const goal = /\b(?:free|need|get|make|clear|save)\b.*?(\d+(?:\.\d+)?) ?(tb|gb|mb)\b/.exec(text);
  if (goal) {
    const unit = { tb: 1e12, gb: 1e9, mb: 1e6 }[goal[2] as "tb" | "gb" | "mb"];
    return { kind: "ability", id: "deep", except: [], goal: Number(goal[1]) * unit };
  }

  const has = (id: Ability) => ABILITIES.find(([a]) => a === id)![1].test(text);
  // "browser downloads", "docker images": a named thing beats a whole area,
  // unless the sentence is really about another ability.
  let first = ABILITIES.find(([, re]) => re.test(text))?.[0];
  // "everything, on all drives" includes the startup disk
  if (first === "drives" && /\b(deep|everything|whole|all|every)\b/.test(text)) first = "deep";
  const topics = topicsIn(text);
  if (topics.length > 0 && !["history", "admin", "trash", "duplicates", "large", "apps"].includes(first ?? "")) {
    return { kind: "find", topics, except: [] };
  }
  if (has("system") && has("developer")) return { kind: "ability", id: "deep", except: [] };
  return first ? { kind: "ability", id: first, except: [] } : { kind: "unknown" };
}

/** Does a listed item belong to one of these topics? */
export function onTopic(topics: Topic[], section: string, name: string, path: string): boolean {
  const parts = `${name} ${path}`.toLowerCase().split(/[^a-z0-9_]+/);
  return topics.some((x) => x.sections?.includes(section) || x.words?.some((w) => parts.includes(w)));
}

/** A drive named in the message: "the Dev drive", "/Volumes/Dev". */
export function driveIn(message: string, volumes: { name: string; mount: string }[]): string | null {
  const text = message.toLowerCase();
  const hit = volumes.find((v) => {
    if (v.mount === "/" || !v.name) return false;
    const name = v.name.toLowerCase().replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    return new RegExp(`(drive|disk|volume|/volumes/)\\s*${name}(?!\\w)|(?<!\\w)${name}\\s+(drive|disk|volume)`).test(text);
  });
  return hit?.mount ?? null;
}
