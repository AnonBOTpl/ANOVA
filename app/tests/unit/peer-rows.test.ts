import assert from "node:assert/strict";
import test from "node:test";

import { DEFAULT_PEER_SORT, peerFlagsTitle, sortPeers } from "../../src/peer-rows.ts";
import type { PeerDto } from "../../src/types.ts";

function peer(ip: string, downloadRate: number, extra: Partial<PeerDto> = {}): PeerDto {
  return {
    ip,
    port: 6881,
    connection: "BT",
    flags: "",
    client: "",
    progressPermille: 0,
    downloadRate,
    uploadRate: 0,
    downloadedBytes: 0,
    uploadedBytes: 0,
    ...extra,
  };
}

test("peers sort by download rate descending by default, ties by IP", () => {
  const rows = [peer("10.0.0.2", 100), peer("10.0.0.10", 500), peer("10.0.0.1", 100)];
  assert.deepEqual(
    sortPeers(rows, DEFAULT_PEER_SORT).map((entry) => entry.ip),
    ["10.0.0.10", "10.0.0.1", "10.0.0.2"],
  );
});

test("peers sort by client name ascending and progress descending", () => {
  const rows = [
    peer("10.0.0.1", 0, { client: "Transmission", progressPermille: 900 }),
    peer("10.0.0.2", 0, { client: "Deluge", progressPermille: 100 }),
  ];
  assert.deepEqual(
    sortPeers(rows, { key: "client", direction: "asc" }).map((entry) => entry.client),
    ["Deluge", "Transmission"],
  );
  assert.deepEqual(
    sortPeers(rows, { key: "progress", direction: "desc" }).map((entry) => entry.ip),
    ["10.0.0.1", "10.0.0.2"],
  );
});

test("flag tooltip explains every letter", () => {
  const title = peerFlagsTitle("D H P");
  assert.match(title, /D — /);
  assert.match(title, /H — /);
  assert.match(title, /P — /);
  assert.equal(peerFlagsTitle(""), "");
});
