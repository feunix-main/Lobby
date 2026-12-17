import assert from "node:assert/strict";
import { test } from "node:test";
import { isTopBandUpdate, updateCheckOutcome } from "./update.ts";

test("checking resolves to up to date on the current version", () => {
  assert.deepEqual(
    updateCheckOutcome({ version: null, current_version: "0.2.1" }),
    { kind: "upToDate", version: "0.2.1" },
  );
});

test("checking resolves to available when a newer version exists", () => {
  assert.deepEqual(
    updateCheckOutcome({ version: "0.2.2", current_version: "0.2.1" }),
    { kind: "available", version: "0.2.2" },
  );
});

test("checking resolves to checkFailed, not verification failed", () => {
  assert.deepEqual(updateCheckOutcome(null), { kind: "checkFailed" });
});

test("checking, up-to-date, and check-failed stay off the top band", () => {
  assert.equal(isTopBandUpdate({ kind: "checking" }), false);
  assert.equal(isTopBandUpdate({ kind: "upToDate", version: "0.2.1" }), false);
  assert.equal(isTopBandUpdate({ kind: "checkFailed" }), false);
  assert.equal(isTopBandUpdate({ kind: "available", version: "0.2.2" }), true);
  assert.equal(isTopBandUpdate({ kind: "failed" }), true);
});
