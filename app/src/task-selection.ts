import { t } from "./i18n.ts";
// Multi-selection model for the task list. Pure functions so the click,
// range and marquee rules can be unit-tested without the DOM.

export interface SelectionState {
  /** Selected task ids, in the order they joined the selection. */
  ids: string[];
  /** The task the details panel shows: the last one clicked or hit. */
  active: string | null;
  /** Range anchor: the last plain or Ctrl click. */
  anchor: string | null;
}

export interface ClickModifiers {
  ctrl: boolean;
  shift: boolean;
}

export interface Rect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface RowRect extends Rect {
  id: string;
}

export function emptySelection(): SelectionState {
  return { ids: [], active: null, anchor: null };
}

export function selectOnly(taskId: string): SelectionState {
  return { ids: [taskId], active: taskId, anchor: taskId };
}

function rangeIds(orderedIds: string[], from: string, to: string): string[] {
  const start = orderedIds.indexOf(from);
  const end = orderedIds.indexOf(to);
  if (start < 0 || end < 0) return [to];
  const [low, high] = start <= end ? [start, end] : [end, start];
  return orderedIds.slice(low, high + 1);
}

/**
 * One row click. Plain replaces the selection, Ctrl toggles one task,
 * Shift selects the visible range from the anchor, Ctrl+Shift adds it.
 */
export function clickSelection(
  state: SelectionState,
  orderedIds: string[],
  taskId: string,
  modifiers: ClickModifiers,
): SelectionState {
  if (modifiers.shift && state.anchor && orderedIds.includes(state.anchor)) {
    const range = rangeIds(orderedIds, state.anchor, taskId);
    const ids = modifiers.ctrl ? [...new Set([...state.ids, ...range])] : range;
    return { ids, active: taskId, anchor: state.anchor };
  }
  if (modifiers.ctrl) {
    if (state.ids.includes(taskId)) {
      const ids = state.ids.filter((id) => id !== taskId);
      return { ids, active: ids[ids.length - 1] ?? null, anchor: taskId };
    }
    return { ids: [...state.ids, taskId], active: taskId, anchor: taskId };
  }
  return selectOnly(taskId);
}

/**
 * A marquee drag: hit rows replace the selection, or join it with Ctrl.
 * The active task is the last row the frame touched.
 */
export function marqueeSelection(
  base: SelectionState,
  hitIds: string[],
  additive: boolean,
): SelectionState {
  const ids = additive ? [...new Set([...base.ids, ...hitIds])] : [...hitIds];
  const active = hitIds[hitIds.length - 1] ?? (additive ? base.active : null);
  return { ids, active, anchor: active };
}

/** Drops ids that no longer exist (removed tasks, a filter change). */
export function pruneSelection(
  state: SelectionState,
  existingIds: string[],
): SelectionState {
  const existing = new Set(existingIds);
  const ids = state.ids.filter((id) => existing.has(id));
  const active =
    state.active && existing.has(state.active)
      ? state.active
      : (ids[ids.length - 1] ?? null);
  const anchor = state.anchor && existing.has(state.anchor) ? state.anchor : active;
  return { ids, active, anchor };
}

export function rectsIntersect(a: Rect, b: Rect): boolean {
  return a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
}

/** Ids of rows the marquee frame touches, in row order. */
export function idsInMarquee(rows: RowRect[], frame: Rect): string[] {
  return rows.filter((row) => rectsIntersect(row, frame)).map((row) => row.id);
}

/** Polish plural for the remove dialog: 1 zadanie, 3 zadania, 12 zadań. */
export function taskCountLabel(count: number): string {
  if (count === 1) return `1 ${t("zadanie")}`;
  const last = count % 10;
  const lastTwo = count % 100;
  if (last >= 2 && last <= 4 && (lastTwo < 12 || lastTwo > 14)) {
    return `${count} ${t("zadania")}`;
  }
  return `${count} ${t("zadań")}`;
}
