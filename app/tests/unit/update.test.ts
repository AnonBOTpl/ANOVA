import assert from "node:assert/strict";
import { test } from "node:test";

import { isNewerVersion, parseVersion } from "../../src/update.ts";

test("version parsing accepts x.y.z with an optional v", () => {
  assert.deepEqual(parseVersion("0.11.1"), [0, 11, 1]);
  assert.deepEqual(parseVersion("v1.0.0"), [1, 0, 0]);
  assert.equal(parseVersion("latest"), null);
  assert.equal(parseVersion("1.0"), null);
});

test("only a strictly newer version counts as an update", () => {
  assert.equal(isNewerVersion("0.11.2", "0.11.1"), true);
  assert.equal(isNewerVersion("0.12.0", "0.11.9"), true);
  assert.equal(isNewerVersion("1.0.0", "0.99.99"), true);
  assert.equal(isNewerVersion("0.11.1", "0.11.1"), false);
  assert.equal(isNewerVersion("0.11.0", "0.11.1"), false);
  assert.equal(isNewerVersion("garbage", "0.11.1"), false);
});
