// Run with `npm run test:unit` (Node 24 strips the types, no build step).
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  agoLabel,
  etaLabel,
  formatBytes,
  formatRate,
  formatSpeed,
  progressLabel,
  progressWidth,
  stateLabel,
  taskMeta,
  taskStateLabel,
  taskTitle,
  trackerStateLabel,
  trackerStateTone,
} from "../../src/format.ts";
import { setLang } from "../../src/i18n.ts";
import type { TaskDto } from "../../src/types.ts";

function task(overrides: Partial<TaskDto> = {}): TaskDto {
  return {
    taskId: "0123456789abcdef0123456789abcdef01234567",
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

test("tracker states word the last announce result", () => {
  assert.equal(trackerStateLabel(undefined), "Oczekiwanie");
  assert.equal(trackerStateLabel("working"), "Działa");
  assert.equal(trackerStateLabel("warning"), "Ostrzeżenie");
  assert.equal(trackerStateLabel("error"), "Błąd");
  assert.equal(trackerStateTone("working"), "done");
  assert.equal(trackerStateTone("error"), "err");
  assert.equal(trackerStateTone(undefined), "idle");
});

test("tracker states and leftovers translate in English", () => {
  setLang("en");
  try {
    assert.equal(trackerStateLabel("working"), "Working");
    assert.equal(trackerStateLabel("warning"), "Warning");
    assert.equal(trackerStateLabel("error"), "Error");
    assert.equal(trackerStateLabel(undefined), "Waiting");
    assert.equal(formatRate(0), "no limit");
    assert.equal(stateLabel(undefined), "Unknown");
  } finally {
    setLang("pl");
  }
});

test("agoLabel words the tracker update age", () => {
  assert.equal(agoLabel(0, 1_000), "—");
  assert.equal(agoLabel(990, 1_000), "przed chwilą");
  assert.equal(agoLabel(880, 1_000), "2 min temu");
  assert.equal(agoLabel(1_000 - 3 * 3600, 1_000), "3 godz. temu");
});

test("formatBytes switches units and keeps one decimal above bytes", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(1536), "1,5 KiB");
  assert.equal(formatBytes(1024 ** 3), "1,0 GiB");
});

test("zero means no limit for a limit and idle for a task", () => {
  assert.equal(formatRate(0), "brak limitu");
  assert.equal(formatRate(262_144), "256,0 KiB/s");
  assert.equal(formatSpeed(0), "—");
  assert.equal(formatSpeed(1024), "1,0 KiB/s");
});

test("progress stays unknown instead of turning into zero percent", () => {
  assert.equal(progressLabel(task()), "—");
  assert.equal(progressWidth(task()), "0%");
  assert.equal(progressLabel(task({ progress: 0.5 })), "50,0 %");
  assert.equal(progressWidth(task({ progress: 1.5 })), "100%");
  assert.equal(progressWidth(task({ progress: -0.2 })), "0%");
});

test("state labels keep the engine error text", () => {
  assert.equal(stateLabel(undefined), "Nieznany");
  assert.equal(stateLabel({ type: "seeding" }), "Seedowanie");
  assert.equal(stateLabel({ type: "error", message: "tracker odrzucił" }), "Błąd: tracker odrzucił");
});

test("task title falls back to the id before metadata arrives", () => {
  assert.equal(taskTitle(task()), "0123456789abcdef");
  assert.equal(
    taskTitle(task({ files: [{ index: 0, path: "bundle/file-a.bin", size: 1, selected: false }] })),
    "bundle",
  );
  assert.equal(
    taskTitle(task({ files: [{ index: 0, path: "bundle\\file-a.bin", size: 1, selected: false }] })),
    "bundle",
  );
});

test("task meta says the state in words and only meaningful numbers", () => {
  assert.equal(
    taskMeta(
      task({
        progress: 0.62,
        downloadRate: 256 * 1024,
        wantedBytes: 1024 * 1024,
        wantedDoneBytes: 512 * 1024,
        peers: 38,
      }),
    ),
    "Pobieranie · 62,0 % · ETA 2 s · 38 peerów",
  );
  assert.equal(
    taskMeta(
      task({
        state: { type: "seeding" },
        progress: 1,
        downloadedBytes: 1000,
        uploadedBytes: 1840,
        peers: 1,
      }),
    ),
    "Seedowanie · ratio 1,84 · 1 peer",
  );
  assert.equal(
    taskMeta(task({ state: { type: "paused" }, paused: true, progress: 0.18 })),
    "Wstrzymane · 18,0 %",
  );
  assert.equal(
    taskMeta(task({ state: { type: "fetchingMetadata" } })),
    "Pobieranie metadanych",
  );
});

test("eta is only shown when the estimate is not a guess", () => {
  const base = {
    progress: 0.5,
    downloadRate: 256 * 1024,
    wantedBytes: 1024 * 1024,
    wantedDoneBytes: 512 * 1024,
  };
  assert.equal(etaLabel(task(base)), "2 s");
  assert.equal(etaLabel(task({ ...base, downloadRate: 0 })), "—");
  assert.equal(etaLabel(task({ ...base, progress: null })), "—");
  assert.equal(etaLabel(task({ ...base, progress: 1 })), "—");
  assert.equal(etaLabel(task({ ...base, paused: true })), "—");
  assert.equal(etaLabel(task({ ...base, state: { type: "notRunning" } })), "—");
  assert.equal(etaLabel(task({ ...base, wantedDoneBytes: 1024 * 1024 })), "—");
  assert.equal(
    etaLabel(
      task({
        ...base,
        wantedBytes: 512 * 1024 * 120,
        wantedDoneBytes: 0,
        downloadRate: 512 * 1024,
      }),
    ),
    "2 min",
  );
});

test("taskStateLabel: a move in flight outranks the torrent state", () => {
  assert.equal(taskStateLabel(task()), "Pobieranie");
  assert.equal(taskStateLabel(task({ movingTo: "D:/archive" })), "Przenoszenie…");
});
