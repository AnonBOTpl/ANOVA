// The WebView's native right-click menu (Reload, Inspect, ...) has no
// place in ANOVA: every surface either has its own context menu or
// should show nothing. One global guard blocks the native menu
// everywhere except text fields, where paste/copy must keep working.
//
// Custom menus are unaffected: their handlers run on the element
// during bubbling, before this window-level listener, and open as
// usual; the guard only stops the browser menu that would follow.

/** What the guard needs to know about the right-clicked element. */
export interface ContextMenuTarget {
  tagName: string;
  /** `type` attribute for inputs, empty otherwise. */
  inputType: string;
  isContentEditable: boolean;
}

const TEXT_INPUT_TYPES = new Set([
  "",
  "text",
  "search",
  "url",
  "tel",
  "email",
  "password",
  "number",
]);

/** True when the native menu must be blocked for this target. */
export function shouldBlockContextMenu(target: ContextMenuTarget | null): boolean {
  if (!target) return true;
  if (target.isContentEditable) return false;
  const tag = target.tagName.toUpperCase();
  if (tag === "TEXTAREA") return false;
  if (tag === "INPUT" && TEXT_INPUT_TYPES.has(target.inputType.toLowerCase())) {
    return false;
  }
  return true;
}

function describeTarget(event: MouseEvent): ContextMenuTarget | null {
  if (!(event.target instanceof Element)) return null;
  // The editable ancestor decides: a click on a span inside a
  // contenteditable region is still a text-field click.
  const editable = event.target.closest("input, textarea, [contenteditable]");
  const element = editable ?? event.target;
  return {
    tagName: element.tagName,
    inputType: element instanceof HTMLInputElement ? element.type : "",
    isContentEditable:
      element instanceof HTMLElement && element.isContentEditable,
  };
}

/** Installs the guard for the whole window. Call once at startup. */
export function installContextMenuGuard(): void {
  window.addEventListener("contextmenu", (event) => {
    if (shouldBlockContextMenu(describeTarget(event))) {
      event.preventDefault();
    }
  });
}
