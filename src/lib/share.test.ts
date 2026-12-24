// Run with: npm test
import assert from "node:assert/strict";
import { test } from "node:test";
import { shareUnfinished } from "./share.ts";

test("asking again while waiting does not start a second question", async () => {
  let asked = 0;
  let answer = (_: number) => {};
  const get = shareUnfinished(() => { asked++; return new Promise<number>((r) => { answer = r; }); });
  const both = [get(), get()];
  assert.equal(asked, 1);
  answer(7);
  assert.deepEqual(await Promise.all(both), [7, 7]);
  const next = get();
  assert.equal(asked, 2, "a finished answer is not kept");
  answer(8);
  assert.equal(await next, 8);
});

test("a failure is passed on and does not block the next question", async () => {
  let asked = 0;
  const get = shareUnfinished(() => (++asked === 1 ? Promise.reject(new Error("no")) : Promise.resolve("ok")));
  await assert.rejects(get(), /no/);
  assert.equal(await get(), "ok");
});
