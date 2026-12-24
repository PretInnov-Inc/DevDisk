// Run with: npm test
import assert from "node:assert/strict";
import { test } from "node:test";
import { listOnce, without } from "./once.ts";

const MB = 1e6;
const item = (path: string, mb: number, rest = {}) =>
  ({ id: path, name: path.split("/").pop(), path, size: mb * MB, sizeKnown: true, safety: "safe", how: "trash", ...rest }) as any;
const section = (id: string, ...items: any[]) => ({ id, icon: "", label: id, desc: "", group: "System", items }) as any;
const flat = (s: any[]) => listOnce(s).flatMap((x) => x.items);

test("the same folder found twice is listed once", () => {
  assert.equal(flat([section("a", item("/x/pip", 5)), section("b", item("/x/pip", 5))]).length, 1);
  assert.equal(flat([section("a", item("/x/pip", 5), item("/x/pip-tools", 5))]).length, 2);
});

test("a tool cache hides the same folder found by a scan", () => {
  const tool = item("npm cache clean --force", 9, { id: "tool:npm", how: "tool", note: "/x/npm" });
  assert.deepEqual(flat([section("a", tool), section("b", item("/x/npm", 9))]).map((i) => i.id), ["tool:npm"]);
});

test("a folder around a listed item counts the rest and is not ticked", () => {
  const [outer, inner] = flat([section("a", item("/x/big/part", 30)), section("b", item("/x/big", 100))]).sort((a, b) => b.size - a.size);
  assert.equal(outer.size, 70 * MB);
  assert.equal(outer.safety, "review");
  assert.match(outer.caution, /part/);
  assert.equal(inner.size, 30 * MB);
});

test("a folder that swallows a doubtful or busy item inherits that", () => {
  const src = item("/t/old", 50);
  const [row] = flat([section("a", src), section("b", item("/t/old/venv", 20, { safety: "review", inUse: "python3 is using it right now" }))]);
  assert.equal(row.safety, "review");
  assert.match(row.inUse, /python3/);
  assert.equal(src.safety, "safe", "the scan result itself is not changed");
});

test("removed paths disappear together with what was inside them", () => {
  const data = { inv: { xs: [{ path: "/a/b" }, { path: "/a/bc" }], t: [{ root: "/a/b/c" }] }, none: null, n: 3 };
  assert.deepEqual(without(data, ["/a/b"]), { inv: { xs: [{ path: "/a/bc" }], t: [] }, none: null, n: 3 });
});
