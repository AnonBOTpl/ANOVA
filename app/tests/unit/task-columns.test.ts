import assert from "node:assert/strict";
import test from "node:test";

import {
  COLUMN_DEFS,
  columnWidth,
  defaultColumnState,
  moveColumn,
  sanitizeColumnState,
  toggleColumn,
  visibleColumns,
} from "../../src/task-columns.ts";

test("defaults show every column in definition order", () => {
  const state = defaultColumnState();
  assert.deepEqual(
    visibleColumns(state).map((def) => def.key),
    COLUMN_DEFS.map((def) => def.key),
  );
});

test("sanitize repairs stored state instead of trusting it", () => {
  const state = sanitizeColumnState({
    order: ["peers", "name", "peers", "bogus", "size"],
    hidden: ["name", "leech", "bogus", "leech"],
    widths: { size: 10, peers: 9999, eta: "wide", name: 200 },
  });
  assert.equal(state.order[0], "name");
  // Seed split out of the old combined column and lands next to Peery.
  assert.equal(state.order[1], "seeds");
  assert.equal(state.order[2], "peers");
  assert.equal(state.order[3], "size");
  assert.equal(new Set(state.order).size, COLUMN_DEFS.length);
  assert.deepEqual(state.hidden, ["leech"]);
  assert.equal(state.widths.size, 56);
  // Count columns cap at 120: a stored 9999 must not leave a huge gap.
  assert.equal(state.widths.peers, 120);
  assert.equal(state.widths.eta, undefined);
  assert.equal(state.widths.name, 220);
});

test("sanitize falls back to defaults for garbage", () => {
  assert.deepEqual(sanitizeColumnState(null), defaultColumnState());
  assert.deepEqual(sanitizeColumnState("nope"), defaultColumnState());
});

test("move reorders but never displaces the name column", () => {
  const state = defaultColumnState();
  const moved = moveColumn(state, "leech", 1);
  assert.deepEqual(moved.order.slice(0, 3), ["name", "leech", "size"]);
  assert.deepEqual(moveColumn(state, "name", 5).order, state.order);
  const clamped = moveColumn(state, "size", 0);
  assert.equal(clamped.order[1], "size");
});

test("toggle hides and shows, name always stays", () => {
  const hidden = toggleColumn(defaultColumnState(), "leech");
  assert.ok(!visibleColumns(hidden).some((def) => def.key === "leech"));
  const shown = toggleColumn(hidden, "leech");
  assert.ok(visibleColumns(shown).some((def) => def.key === "leech"));
  assert.deepEqual(toggleColumn(defaultColumnState(), "name").hidden, []);
});

test("width falls back to the definition default", () => {
  const state = defaultColumnState();
  const size = COLUMN_DEFS.find((def) => def.key === "size")!;
  const name = COLUMN_DEFS.find((def) => def.key === "name")!;
  assert.equal(columnWidth(state, size), 92);
  assert.equal(columnWidth(state, name), 460);
  state.widths.size = 140;
  assert.equal(columnWidth(state, size), 140);
});
