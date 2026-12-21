// Run with `npm run test:unit` (Node 24 strips the types, no build step).
import assert from "node:assert/strict";
import { test } from "node:test";

import { DEFAULT_THEME, THEMES, themeById } from "../../src/theme.ts";

const ROLES = [
  "bg",
  "menu",
  "tool",
  "panel",
  "head",
  "line",
  "line2",
  "text",
  "dim",
  "accent",
  "onAccent",
  "sel",
  "track",
  "tline",
  "down",
  "up",
  "ok",
  "warn",
  "bad",
] as const;

test("every palette fills every colour role with a hex value", () => {
  for (const theme of THEMES) {
    for (const role of ROLES) {
      assert.match(
        theme.tokens[role],
        /^#[0-9a-f]{6}$/i,
        `${theme.id}.${role} must be a hex colour`,
      );
    }
  }
});

test("palette ids are unique and unknown ids fall back to the default", () => {
  const ids = THEMES.map((theme) => theme.id);
  assert.equal(new Set(ids).size, ids.length);
  assert.equal(themeById("nie-ma-takiego").id, DEFAULT_THEME);
});

test("the default palette separates accent, download and upload", () => {
  const grafit = themeById(DEFAULT_THEME);
  assert.notEqual(grafit.tokens.accent, grafit.tokens.down);
  assert.notEqual(grafit.tokens.down, grafit.tokens.up);
  assert.notEqual(grafit.tokens.accent, grafit.tokens.onAccent);
});
