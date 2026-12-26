// Run with `npm run test:unit` (Node 24 strips the types, no build step).
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  buildFileTree,
  defaultSelection,
  folderSelectionState,
  indicesForRows,
  selectedBytes,
  splitPath,
  toggleIndices,
  visibleTreeRows,
} from "../../src/file-tree.ts";
import type { FileDto } from "../../src/types.ts";

const files: FileDto[] = [
  { index: 0, path: "bundle/file-a.bin", size: 100, selected: false },
  { index: 1, path: "bundle/sub/file-b.bin", size: 200, selected: false },
  { index: 2, path: "readme.txt", size: 50, selected: false },
];

test("paths accept both separators and ignore empty segments", () => {
  assert.deepEqual(splitPath("bundle\\sub/file.bin"), ["bundle", "sub", "file.bin"]);
  assert.deepEqual(splitPath("/bundle//file.bin"), ["bundle", "file.bin"]);
  assert.deepEqual(splitPath(""), []);
});

test("the tree puts folders first and sums their files", () => {
  const tree = buildFileTree(files);
  assert.deepEqual(
    tree.map((row) => [row.key, row.depth, row.folder, row.size, row.indices]),
    [
      ["d:bundle", 0, true, 300, [0, 1]],
      ["d:bundle/sub", 1, true, 200, [1]],
      ["f:1", 2, false, 200, [1]],
      ["f:0", 1, false, 100, [0]],
      ["f:2", 0, false, 50, [2]],
    ],
  );
});

test("all files are selected by default (D2)", () => {
  assert.deepEqual(defaultSelection(files), [0, 1, 2]);
  assert.deepEqual(defaultSelection([]), []);
});

test("a folder is all, none or partial depending on its files", () => {
  const [bundle, sub] = buildFileTree(files);
  assert.equal(folderSelectionState(bundle, new Set()), "none");
  assert.equal(folderSelectionState(bundle, new Set([0])), "partial");
  assert.equal(folderSelectionState(bundle, new Set([0, 1])), "all");
  assert.equal(folderSelectionState(sub, new Set([0])), "none");
  assert.equal(folderSelectionState(sub, new Set([1])), "all");
});

test("toggling a folder keeps the selection sorted and unique", () => {
  const [bundle] = buildFileTree(files);
  assert.deepEqual(toggleIndices([2], bundle.indices, true), [0, 1, 2]);
  assert.deepEqual(toggleIndices([0, 1, 2], bundle.indices, false), [2]);
  assert.deepEqual(toggleIndices([0, 1], [0, 1], true), [0, 1]);
  assert.deepEqual(toggleIndices([], [1], false), []);
});

test("only the selected files count towards the size", () => {
  assert.equal(selectedBytes(files, [0, 2]), 150);
  assert.equal(selectedBytes(files, []), 0);
  assert.equal(selectedBytes(files, [0, 1, 2]), 350);
});

test("sorting by size keeps folders before files", () => {
  const sized: FileDto[] = [
    { index: 0, path: "bundle/small.bin", size: 10, selected: false },
    { index: 1, path: "bundle/large.bin", size: 500, selected: false },
  ];
  assert.deepEqual(
    buildFileTree(sized, { key: "size", direction: "asc" }).map((row) => row.key),
    ["d:bundle", "f:0", "f:1"],
  );
  assert.deepEqual(
    buildFileTree(sized, { key: "size", direction: "desc" }).map((row) => row.key),
    ["d:bundle", "f:1", "f:0"],
  );
});

test("a collapsed folder hides its descendants until it is expanded", () => {
  const tree = buildFileTree(files);
  assert.deepEqual(visibleTreeRows(tree, new Set()), tree);
  assert.deepEqual(
    visibleTreeRows(tree, new Set(["d:bundle"])).map((row) => row.key),
    ["d:bundle", "f:2"],
  );
  assert.deepEqual(
    visibleTreeRows(tree, new Set(["d:bundle/sub"])).map((row) => row.key),
    ["d:bundle", "d:bundle/sub", "f:0", "f:2"],
  );
});

test("a highlighted group covers folder descendants exactly once", () => {
  const tree = buildFileTree(files);
  assert.deepEqual(indicesForRows(tree, new Set(["d:bundle", "f:1"])), [0, 1]);
  assert.deepEqual(indicesForRows(tree, new Set(["f:0", "f:2"])), [0, 2]);
  assert.deepEqual(indicesForRows(tree, new Set()), []);
});
