import assert from "node:assert/strict";
import test from "node:test";
import {
  DEFAULT_ACTIVITY_CATEGORIES,
  categoryLabel,
  filterActivity,
} from "../../src/activity.ts";
import type { ActivityEventDto } from "../../src/types.ts";

function entry(partial: Partial<ActivityEventDto>): ActivityEventDto {
  return {
    id: 1,
    taskId: "task-a",
    category: "task",
    level: "info",
    message: "event",
    count: 1,
    firstAt: 100,
    lastAt: 100,
    ...partial,
  };
}

test("default categories keep peers and pieces opt-in", () => {
  assert.ok(!DEFAULT_ACTIVITY_CATEGORIES.includes("peer"));
  assert.ok(!DEFAULT_ACTIVITY_CATEGORIES.includes("piece"));
  assert.ok(DEFAULT_ACTIVITY_CATEGORIES.includes("error"));
});

test("filter keeps the task and session-wide entries, newest first", () => {
  const entries = [
    entry({ id: 1, lastAt: 100 }),
    entry({ id: 2, taskId: "task-b", lastAt: 300 }),
    entry({ id: 3, taskId: null, category: "error", level: "error", lastAt: 200 }),
    entry({ id: 4, category: "peer", lastAt: 400 }),
  ];
  const shown = filterActivity(
    entries,
    "task-a",
    new Set(DEFAULT_ACTIVITY_CATEGORIES),
    new Set(["info", "warning", "error"]),
  );
  assert.deepEqual(
    shown.map((e) => e.id),
    [3, 1],
  );
});

test("level filter hides info when only warnings and errors are on", () => {
  const entries = [
    entry({ id: 1, level: "info" }),
    entry({ id: 2, category: "hash", level: "warning", lastAt: 101 }),
  ];
  const shown = filterActivity(
    entries,
    "task-a",
    new Set(DEFAULT_ACTIVITY_CATEGORIES),
    new Set(["warning", "error"]),
  );
  assert.deepEqual(
    shown.map((e) => e.id),
    [2],
  );
});

test("category labels are Polish", () => {
  assert.equal(categoryLabel("peer"), "Peerowie");
  assert.equal(categoryLabel("hash"), "Hashe");
});
