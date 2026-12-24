// Run with: npm test
import assert from "node:assert/strict";
import { test } from "node:test";
import { driveIn, onTopic, understand } from "./intent.ts";

const short = (m: string) => {
  const i = understand(m);
  if (i.kind === "ability") return i.id + (i.except.length ? ` -${i.except.map((x) => x.id)}` : "");
  if (i.kind === "find") return `find ${i.topics.map((x) => x.id)}` + (i.except.length ? ` -${i.except.map((x) => x.id)}` : "");
  if (i.kind === "leave") return i.all ? "leave all" : `leave ${i.topics.map((x) => x.id)}`;
  return i.kind;
};

test("a refusal is never read as a request to clean", () => {
  for (const [said, meant] of [
    ["make sure do not clean any caches or anything yet", "leave all"],
    ["don't clean docker", "leave docker"],
    ["Don’t touch my downloads", "leave downloads"],
    ["keep node_modules", "leave node_modules"],
    ["please never delete it", "leave all"],
    ["no", "leave all"], ["stop", "leave all"], ["not now", "leave all"],
    ["clean everything except docker and xcode", "deep -docker,xcode"],
    ["clean developer caches but not npm", "developer -npm"],
    ["clean everything except my thesis", "unknown"],
    ["I don't know", "unknown"],
  ]) assert.equal(short(said), meant, said);
});

test("only a plain yes means clean", () => {
  for (const m of ["clean them", "yes", "go ahead", "ok, clean it", "Delete the safe ones!"]) assert.equal(short(m), "clean", m);
  for (const m of ["yes but keep docker", "clean", "can you clean it later", "what would it delete"]) assert.notEqual(short(m), "clean", m);
});

test("ordinary requests", () => {
  for (const [said, meant] of [
    ["deep clean my mac", "deep"], ["clean", "deep"], ["my mac is slow", "deep"],
    ["check system and developer junk", "deep"], ["developer caches", "developer"],
    ["deep clean everything, all drives", "deep"], ["scan all connected drives", "deep"],
    ["system", "system"], ["what about my external drives?", "drives"],
    ["how much docker junk is there", "find docker"], ["old node_modules", "find node_modules"],
    ["pnpm", "find pnpm"], ["clear system logs", "admin"], ["flush dns", "admin"],
    ["find big files", "large"], ["duplicates", "duplicates"], ["uninstall an app", "apps"],
    ["how full is my disk", "space"], ["empty the trash", "trash"], ["undo", "history"],
    ["what can you do", "help"], ["hello", "help"], ["preview", "preview"], ["go through them", "decide"],
    ["scan again", "rescan"], ["qwerty", "unknown"], ["", "unknown"],
  ]) assert.equal(short(said), meant, said);
});

test("a wanted amount becomes a goal", () => {
  const i = understand("I need to free up 20 GB");
  assert.ok(i.kind === "ability" && i.id === "deep" && i.goal === 20e9);
});

test("topics match whole words only", () => {
  const pip = understand("pip"), npm = understand("npm");
  assert.ok(pip.kind === "find" && npm.kind === "find");
  assert.ok(onTopic(pip.topics, "tools", "pip", "/x/Caches/pip"));
  assert.ok(!onTopic(pip.topics, "tools", "Pipeline", "/x/pipeline"));
  assert.ok(!onTopic(npm.topics, "tools", "pnpm", "/x/.pnpm-store"));
});

test("a drive needs to be called a drive", () => {
  const v = [{ name: "Macintosh HD", mount: "/" }, { name: "Mac", mount: "/Volumes/Mac" }, { name: "Dev", mount: "/Volumes/Dev" }];
  assert.equal(driveIn("clean my mac", v), null);
  assert.equal(driveIn("dev caches", v), null);
  assert.equal(driveIn("what is on the Dev drive", v), "/Volumes/Dev");
  assert.equal(driveIn("check /Volumes/Mac", v), "/Volumes/Mac");
});
