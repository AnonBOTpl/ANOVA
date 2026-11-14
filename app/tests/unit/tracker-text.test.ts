import assert from "node:assert/strict";
import { test } from "node:test";

import { textToTrackers, trackersToText } from "../../src/tracker-text.ts";

test("pasted tracker lists keep blank-line tiers", () => {
  const parsed = textToTrackers(
    "udp://tracker.one:6969/announce\nhttps://tracker.two/announce\n\nhttps://fallback.example/announce",
  );
  assert.equal(parsed.error, null);
  assert.deepEqual(parsed.trackers, [
    { url: "udp://tracker.one:6969/announce", tier: 0 },
    { url: "https://tracker.two/announce", tier: 0 },
    { url: "https://fallback.example/announce", tier: 1 },
  ]);
});

test("tracker text round-trips and rejects duplicate URLs", () => {
  const text = trackersToText([
    { url: "udp://tracker.one:6969/announce", tier: 0 },
    { url: "https://fallback.example/announce", tier: 1 },
  ]);
  assert.equal(
    text,
    "udp://tracker.one:6969/announce\n\nhttps://fallback.example/announce",
  );
  const parsed = textToTrackers(text);
  assert.equal(parsed.error, null);
  assert.deepEqual(parsed.trackers, [
    { url: "udp://tracker.one:6969/announce", tier: 0 },
    { url: "https://fallback.example/announce", tier: 1 },
  ]);

  const duplicate = textToTrackers("udp://a\nudp://a");
  assert.match(duplicate.error ?? "", /więcej niż raz/);
});

test("an empty tracker text removes every tracker", () => {
  const parsed = textToTrackers(" \n\n ");
  assert.equal(parsed.error, null);
  assert.deepEqual(parsed.trackers, []);
});
