import assert from "node:assert/strict";
import test from "node:test";

import {
  clickSelection,
  emptySelection,
  idsInMarquee,
  marqueeSelection,
  pruneSelection,
  selectOnly,
  taskCountLabel,
} from "../../src/task-selection.ts";

const ORDER = ["a", "b", "c", "d", "e"];

test("plain click selects only the clicked task", () => {
  const state = clickSelection(selectOnly("a"), ORDER, "c", { ctrl: false, shift: false });
  assert.deepEqual(state, { ids: ["c"], active: "c", anchor: "c" });
});

test("ctrl click toggles tasks in and out of the selection", () => {
  let state = selectOnly("a");
  state = clickSelection(state, ORDER, "c", { ctrl: true, shift: false });
  assert.deepEqual(state.ids, ["a", "c"]);
  assert.equal(state.active, "c");
  state = clickSelection(state, ORDER, "c", { ctrl: true, shift: false });
  assert.deepEqual(state.ids, ["a"]);
  // Active falls back to a remaining selected task.
  assert.equal(state.active, "a");
  state = clickSelection(state, ORDER, "a", { ctrl: true, shift: false });
  assert.deepEqual(state.ids, []);
  assert.equal(state.active, null);
});

test("shift click selects the visible range from the anchor", () => {
  let state = selectOnly("b");
  state = clickSelection(state, ORDER, "d", { ctrl: false, shift: true });
  assert.deepEqual(state.ids, ["b", "c", "d"]);
  assert.equal(state.active, "d");
  assert.equal(state.anchor, "b");
  // The range also works upwards and re-anchors only on plain clicks.
  state = clickSelection(state, ORDER, "a", { ctrl: false, shift: true });
  assert.deepEqual(state.ids, ["a", "b"]);
});

test("ctrl+shift adds the range to the existing selection", () => {
  let state = selectOnly("e");
  state = clickSelection(state, ORDER, "b", { ctrl: true, shift: false });
  state = clickSelection(state, ORDER, "d", { ctrl: true, shift: true });
  assert.deepEqual(state.ids, ["e", "b", "c", "d"]);
  assert.equal(state.active, "d");
});

test("shift without a usable anchor falls back to a plain click", () => {
  const state = clickSelection(emptySelection(), ORDER, "c", { ctrl: false, shift: true });
  assert.deepEqual(state.ids, ["c"]);
});

test("marquee replaces the selection, ctrl marquee adds to it", () => {
  const base = selectOnly("a");
  assert.deepEqual(marqueeSelection(base, ["c", "d"], false), {
    ids: ["c", "d"],
    active: "d",
    anchor: "d",
  });
  assert.deepEqual(marqueeSelection(base, ["c", "d"], true).ids, ["a", "c", "d"]);
  assert.deepEqual(marqueeSelection(base, [], false).ids, []);
  assert.equal(marqueeSelection(base, [], true).active, "a");
});

test("marquee hits rows the frame touches, in row order", () => {
  const rows = ORDER.map((id, index) => ({
    id,
    left: 0,
    right: 400,
    top: index * 56,
    bottom: index * 56 + 56,
  }));
  assert.deepEqual(
    idsInMarquee(rows, { left: 10, right: 100, top: 60, bottom: 170 }),
    ["b", "c", "d"],
  );
  assert.deepEqual(idsInMarquee(rows, { left: 500, right: 600, top: 0, bottom: 300 }), []);
});

test("prune drops removed tasks and repairs active and anchor", () => {
  const state = { ids: ["a", "c", "d"], active: "c", anchor: "c" };
  assert.deepEqual(pruneSelection(state, ["a", "d"]), {
    ids: ["a", "d"],
    active: "d",
    anchor: "d",
  });
  assert.deepEqual(pruneSelection(state, []), { ids: [], active: null, anchor: null });
});

test("remove dialog count uses Polish plurals", () => {
  assert.equal(taskCountLabel(1), "1 zadanie");
  assert.equal(taskCountLabel(2), "2 zadania");
  assert.equal(taskCountLabel(4), "4 zadania");
  assert.equal(taskCountLabel(5), "5 zadań");
  assert.equal(taskCountLabel(12), "12 zadań");
  assert.equal(taskCountLabel(22), "22 zadania");
  assert.equal(taskCountLabel(25), "25 zadań");
});
