import assert from "node:assert/strict";
import test from "node:test";

import {
  isNewerVersion,
  parseVersion,
  renderMarkdownLite,
  shouldShowChangelog,
} from "../../src/update.ts";

test("version parsing accepts x.y.z with an optional v", () => {
  assert.deepEqual(parseVersion("0.11.1"), [0, 11, 1]);
  assert.deepEqual(parseVersion("v1.0.0"), [1, 0, 0]);
  assert.equal(parseVersion("latest"), null);
  assert.equal(parseVersion("1.0"), null);
});

test("version comparison is numeric per component", () => {
  assert.equal(isNewerVersion("0.13.0", "0.12.9"), true);
  assert.equal(isNewerVersion("1.0.0", "0.99.99"), true);
  assert.equal(isNewerVersion("0.13.0", "0.13.0"), false);
  assert.equal(isNewerVersion("0.12.0", "0.13.0"), false);
  assert.equal(isNewerVersion("v0.14.0", "0.13.0"), true);
  assert.equal(isNewerVersion("garbage", "0.13.0"), false);
});

test("changelog banner only after a recorded older version", () => {
  assert.equal(shouldShowChangelog(null, "0.13.0"), false);
  assert.equal(shouldShowChangelog("0.12.0", "0.13.0"), true);
  assert.equal(shouldShowChangelog("0.13.0", "0.13.0"), false);
  assert.equal(shouldShowChangelog("0.14.0", "0.13.0"), false);
  assert.equal(shouldShowChangelog("broken", "0.13.0"), false);
});

test("markdown lite renders headings, lists, bold, code and links", () => {
  const html = renderMarkdownLite(
    "## Added\n\n- **Peers** tab\n- `bans.txt` file\n\nSee [release](https://example.com/r).",
  );
  assert.match(html, /<h4>Added<\/h4>/);
  assert.match(html, /<li><strong>Peers<\/strong> tab<\/li>/);
  assert.match(html, /<li><code>bans\.txt<\/code> file<\/li>/);
  assert.match(html, /data-external="https:\/\/example\.com\/r"/);
});

test("markdown lite escapes raw html in notes", () => {
  const html = renderMarkdownLite("<script>alert(1)</script>");
  assert.equal(html.includes("<script>"), false);
  assert.match(html, /&lt;script&gt;/);
});
