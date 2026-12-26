// Run with `npm run test:unit` (Node 24 strips the types, no build step).
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  countTasks,
  filterTasks,
  isActiveTask,
  isDoneTask,
  isPausedTask,
  kibInputToBps,
  sortTasks,
  totalRates,
} from "../../src/task-filter.ts";
import type { TaskDto } from "../../src/types.ts";

function task(overrides: Partial<TaskDto> = {}): TaskDto {
  return {
    taskId: "aaaa1111bbbb2222cccc",
    state: { type: "downloading" },
    savePath: "C:/Downloads",
    movingTo: null,
    paused: false,
    files: [],
    downloadedBytes: 0,
    uploadedBytes: 0,
    downloadRate: 0,
    uploadRate: 0,
    limits: { downloadBps: 0, uploadBps: 0 },
    trackers: [],
    trackerStatuses: [],
    peers: 0,
    seeds: 0,
    leechers: 0,
    totalBytes: 0,
    wantedBytes: 0,
    wantedDoneBytes: 0,
    progress: null,
    addedAtMs: 0,
    infoHash: null,
    pieceCount: 0,
    pieceLength: 0,
    ...overrides,
  };
}

const files = [{ index: 0, path: "bundle/file-a.bin", size: 1, selected: true }];

test("classification uses the pause intent and the engine state", () => {
  assert.equal(isActiveTask(task()), true);
  assert.equal(isActiveTask(task({ paused: true })), false);
  assert.equal(isActiveTask(task({ state: { type: "paused" } })), false);
  assert.equal(isPausedTask(task({ paused: true })), true);
  assert.equal(isPausedTask(task({ state: { type: "paused" } })), true);
  assert.equal(isDoneTask(task({ state: { type: "seeding" } })), true);
  assert.equal(isDoneTask(task({ state: { type: "finished" } })), true);
  assert.equal(isActiveTask(task({ state: { type: "seeding" } })), false);
});

test("counts describe the whole list", () => {
  const tasks = [
    task(),
    task({ paused: true }),
    task({ state: { type: "seeding" } }),
    task({ state: { type: "awaitingSelection" } }),
  ];
  assert.deepEqual(countTasks(tasks), { all: 4, active: 1, done: 1, paused: 1 });
});

test("filters combine the tab and the search text", () => {
  const downloading = task({ taskId: "1111", files });
  const seeding = task({ taskId: "2222", state: { type: "seeding" }, files });
  const paused = task({ taskId: "3333", paused: true, files });
  const tasks = [downloading, seeding, paused];

  assert.deepEqual(filterTasks(tasks, "all", ""), tasks);
  assert.deepEqual(filterTasks(tasks, "active", ""), [downloading]);
  assert.deepEqual(filterTasks(tasks, "done", ""), [seeding]);
  assert.deepEqual(filterTasks(tasks, "paused", ""), [paused]);
  assert.deepEqual(filterTasks(tasks, "all", "  BUNDLE "), tasks);
  assert.deepEqual(filterTasks(tasks, "done", "bundle"), [seeding]);
  assert.deepEqual(filterTasks(tasks, "active", "3333"), []);
  assert.deepEqual(filterTasks(tasks, "paused", "3333"), [paused]);
  assert.deepEqual(filterTasks(tasks, "all", "nope"), []);
});

test("rates are summed over every task", () => {
  const tasks = [
    task({ downloadRate: 100, uploadRate: 10 }),
    task({ downloadRate: 250, uploadRate: 40 }),
  ];
  assert.deepEqual(totalRates(tasks), { download: 350, upload: 50 });
  assert.deepEqual(totalRates([]), { download: 0, upload: 0 });
});

test("sorting follows a column and reverses on the second click", () => {
  const alpha = task({
    taskId: "alpha",
    files: [{ index: 0, path: "Alpha/file.bin", size: 1, selected: true }],
    totalBytes: 300,
    progress: 0.2,
    wantedBytes: 300,
    wantedDoneBytes: 60,
  });
  const beta = task({
    taskId: "beta",
    files: [{ index: 0, path: "Beta/file.bin", size: 1, selected: true }],
    totalBytes: 100,
    progress: 0.9,
    wantedBytes: 100,
    wantedDoneBytes: 90,
  });
  const tasks = [beta, alpha];

  assert.deepEqual(sortTasks(tasks, "name", "asc").map((entry) => entry.taskId), [
    "alpha",
    "beta",
  ]);
  assert.deepEqual(sortTasks(tasks, "name", "desc").map((entry) => entry.taskId), [
    "beta",
    "alpha",
  ]);
  assert.deepEqual(sortTasks(tasks, "size", "desc").map((entry) => entry.taskId), [
    "alpha",
    "beta",
  ]);
  assert.deepEqual(sortTasks(tasks, "progress", "desc").map((entry) => entry.taskId), [
    "beta",
    "alpha",
  ]);
  assert.deepEqual(sortTasks(tasks, "eta", "asc").map((entry) => entry.taskId), [
    "beta",
    "alpha",
  ]);
  assert.deepEqual(tasks.map((entry) => entry.taskId), ["beta", "alpha"]);
});

test("bar input treats empty and invalid values as no limit", () => {
  assert.equal(kibInputToBps("1024"), 1_048_576);
  assert.equal(kibInputToBps("1.5"), 1536);
  assert.equal(kibInputToBps(""), 0);
  assert.equal(kibInputToBps("abc"), 0);
  assert.equal(kibInputToBps("-8"), 0);
});
