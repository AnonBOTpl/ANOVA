// Run with `npm run test:unit` (Node 24 strips the types, no build step).
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  SelectionSync,
  withFileSelection,
  withTaskSelection,
} from "../../src/selection-sync.ts";
import type { TaskDto } from "../../src/types.ts";

function task(selected: boolean[]): TaskDto {
  return {
    taskId: "task-1",
    state: { type: "downloading" },
    savePath: "C:\\downloads",
    movingTo: null,
    paused: false,
    files: selected.map((isSelected, index) => ({
      index,
      path: `file-${index}.bin`,
      size: 100,
      selected: isSelected,
    })),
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
    totalBytes: selected.length * 100,
    wantedBytes: 0,
    wantedDoneBytes: 0,
    progress: null,
    addedAtMs: 0,
    infoHash: null,
    pieceCount: 0,
    pieceLength: 0,
  };
}

function tick(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

test("a selection is applied locally before the engine confirms it", () => {
  const original = task([true, false]);
  const selected = withFileSelection(original.files, [1]);
  assert.deepEqual(selected.map((file) => file.selected), [false, true]);

  const updated = withTaskSelection([original], original.taskId, [1]);
  assert.deepEqual(updated[0].files.map((file) => file.selected), [false, true]);
  assert.equal(updated[0].savePath, original.savePath);
  assert.deepEqual(
    withTaskSelection([task([true, true])], "other", [0])[0].files.map((file) => file.selected),
    [true, true],
  );
});

test("a stale snapshot cannot revert a pending checkbox", async () => {
  let release!: () => void;
  const sync = new SelectionSync({
    send: () => {
      return new Promise<void>((resolve) => {
        release = resolve;
      });
    },
    refresh: async () => undefined,
    onError: (_taskId, error) => {
      throw error;
    },
  });
  const original = task([true, false]);

  sync.request(original.taskId, [1]);
  // This is what the one-second poll returns before the engine has applied
  // the command; the overlay must still show the clicked file.
  assert.deepEqual(
    sync.overlay([original])[0].files.map((file) => file.selected),
    [false, true],
  );

  release();
  await tick();
  await tick();
  assert.deepEqual(
    sync.overlay([original])[0].files.map((file) => file.selected),
    [true, false],
  );
});

test("rapid clicks send the newest selection and skip the superseded one", async () => {
  const sent: number[][] = [];
  const releases: Array<() => void> = [];
  const sync = new SelectionSync({
    send: (_taskId, selected) => {
      sent.push(selected);
      return new Promise<void>((resolve) => releases.push(resolve));
    },
    refresh: async () => undefined,
    onError: (_taskId, error) => {
      throw error;
    },
  });
  const id = task([true, false]).taskId;

  sync.request(id, [1]);
  sync.request(id, [0, 1]);
  assert.deepEqual(sent, [[1]]);

  releases[0]();
  await tick();
  await tick();
  assert.deepEqual(sent, [[1], [0, 1]]);

  releases[1]();
  await tick();
  await tick();
  assert.deepEqual(sent, [[1], [0, 1]]);
});
