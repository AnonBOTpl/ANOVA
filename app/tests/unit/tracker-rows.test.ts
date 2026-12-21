import assert from "node:assert/strict";
import test from "node:test";

import { sortTrackerRows, trackerCountLabel, type TrackerRow } from "../../src/tracker-rows.ts";
import type { TrackerState } from "../../src/types.ts";

function row(url: string, state: TrackerState | null, tier: number | null = 0): TrackerRow {
  return {
    url,
    tier,
    status: state
      ? { url, state, peers: null, seeds: null, leechers: null, message: null, updatedAt: 0 }
      : null,
  };
}

test("trackers sort working first, dead last, then tier and URL", () => {
  const rows = [
    row("udp://z.example/announce", "error"),
    row("udp://b.example/announce", "working", 1),
    row("udp://a.example/announce", null),
    row("udp://c.example/announce", "warning"),
    row("udp://d.example/announce", "working", 0),
    row("udp://e.example/announce", "unknown"),
  ];
  assert.deepEqual(
    sortTrackerRows(rows).map((entry) => entry.url),
    [
      "udp://d.example/announce",
      "udp://b.example/announce",
      "udp://c.example/announce",
      "udp://a.example/announce",
      "udp://e.example/announce",
      "udp://z.example/announce",
    ],
  );
});

test("sorting does not mutate the input and ignores volatile numbers", () => {
  const rows = [row("udp://b.example/announce", "working"), row("udp://a.example/announce", "working")];
  const sorted = sortTrackerRows(rows);
  assert.equal(rows[0].url, "udp://b.example/announce");
  assert.deepEqual(sorted.map((entry) => entry.url), [
    "udp://a.example/announce",
    "udp://b.example/announce",
  ]);
});

test("tracker count label uses Polish plurals", () => {
  assert.equal(trackerCountLabel(1), "1 tracker");
  assert.equal(trackerCountLabel(3), "3 trackery");
  assert.equal(trackerCountLabel(12), "12 trackerów");
  assert.equal(trackerCountLabel(22), "22 trackery");
});
