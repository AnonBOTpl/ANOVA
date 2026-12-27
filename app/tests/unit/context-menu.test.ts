import assert from "node:assert/strict";
import test from "node:test";

import { shouldBlockContextMenu } from "../../src/context-menu.ts";

test("native menu is blocked outside text fields", () => {
  assert.equal(shouldBlockContextMenu(null), true);
  assert.equal(
    shouldBlockContextMenu({ tagName: "DIV", inputType: "", isContentEditable: false }),
    true,
  );
  assert.equal(
    shouldBlockContextMenu({ tagName: "BUTTON", inputType: "", isContentEditable: false }),
    true,
  );
  assert.equal(
    shouldBlockContextMenu({ tagName: "INPUT", inputType: "checkbox", isContentEditable: false }),
    true,
  );
  assert.equal(
    shouldBlockContextMenu({ tagName: "SELECT", inputType: "", isContentEditable: false }),
    true,
  );
});

test("text fields keep the native menu for paste and copy", () => {
  for (const inputType of ["", "text", "search", "url", "tel", "email", "password", "number"]) {
    assert.equal(
      shouldBlockContextMenu({ tagName: "INPUT", inputType, isContentEditable: false }),
      false,
      `input type ${inputType || "(none)"}`,
    );
  }
  assert.equal(
    shouldBlockContextMenu({ tagName: "TEXTAREA", inputType: "", isContentEditable: false }),
    false,
  );
  assert.equal(
    shouldBlockContextMenu({ tagName: "DIV", inputType: "", isContentEditable: true }),
    false,
  );
});
