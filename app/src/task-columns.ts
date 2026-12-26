import type { TaskSortKey } from "./task-filter";

/**
 * The task table's columns as data: order, visibility and widths are the
 * user's, persisted locally. The name column is special — always first and
 * always visible. Every column has a real fixed width; only the last
 * visible column stretches to fill leftover space. That is what makes a
 * resize drag move the column's right edge with the mouse instead of a
 * flexible neighbour silently absorbing the change.
 */
export type ColumnKey = TaskSortKey;

export interface ColumnDef {
  key: ColumnKey;
  label: string;
  /** Width in px; for the name column this is the minimum it stretches from. */
  defaultWidth: number;
  minWidth?: number;
  maxWidth?: number;
  numeric?: boolean;
  title?: string;
}

export const COLUMN_DEFS: ColumnDef[] = [
  { key: "name", label: "Nazwa", defaultWidth: 460, minWidth: 220, maxWidth: 900 },
  { key: "size", label: "Rozmiar", defaultWidth: 92, numeric: true },
  { key: "progress", label: "Postęp", defaultWidth: 76, numeric: true },
  { key: "state", label: "Stan", defaultWidth: 132 },
  {
    key: "eta",
    label: "Pozostało",
    defaultWidth: 88,
    numeric: true,
    title: "Szacowany czas do końca wybranego podzbioru; kliknięcie sortuje po pozostałych bajtach",
  },
  { key: "downloaded", label: "Pobrane", defaultWidth: 84, numeric: true },
  { key: "uploaded", label: "Wysłane", defaultWidth: 84, numeric: true },
  { key: "downRate", label: "Pobieranie ↓", defaultWidth: 104, minWidth: 96, numeric: true, title: "Prędkość pobierania" },
  { key: "upRate", label: "Wysyłanie ↑", defaultWidth: 104, minWidth: 96, numeric: true, title: "Prędkość wysyłania" },
  { key: "seeds", label: "Seed", defaultWidth: 64, maxWidth: 120, numeric: true, title: "Seedy zgłaszane przez swarm" },
  { key: "peers", label: "Peery", defaultWidth: 64, maxWidth: 120, numeric: true, title: "Połączone peery" },
  {
    key: "leech",
    label: "Leech",
    defaultWidth: 64,
    maxWidth: 120,
    numeric: true,
    title: "Leechowie w swarmie, którzy nie ukończyli pobierania",
  },
];

export const MIN_COLUMN_WIDTH = 56;
export const MAX_COLUMN_WIDTH = 900;

export interface ColumnState {
  order: ColumnKey[];
  hidden: ColumnKey[];
  widths: Partial<Record<ColumnKey, number>>;
}

export function defaultColumnState(): ColumnState {
  return { order: COLUMN_DEFS.map((def) => def.key), hidden: [], widths: {} };
}

function isColumnKey(value: unknown): value is ColumnKey {
  return COLUMN_DEFS.some((def) => def.key === value);
}

export function clampColumnWidth(value: number, def?: ColumnDef): number {
  const min = def?.minWidth ?? MIN_COLUMN_WIDTH;
  const max = def?.maxWidth ?? (def?.key === "name" ? 900 : MAX_COLUMN_WIDTH);
  return Math.min(max, Math.max(min, Math.round(value)));
}

/**
 * Whatever was stored becomes a usable state: unknown or repeated keys drop
 * out, missing columns come back at the end, the name column is forced first
 * and visible, widths are clamped.
 */
export function sanitizeColumnState(raw: unknown): ColumnState {
  const state = defaultColumnState();
  if (!raw || typeof raw !== "object") return state;
  const stored = raw as Partial<ColumnState>;

  if (Array.isArray(stored.order)) {
    const seen = new Set<ColumnKey>();
    const order: ColumnKey[] = [];
    for (const key of stored.order) {
      if (isColumnKey(key) && key !== "name" && !seen.has(key)) {
        seen.add(key);
        order.push(key);
      }
    }
    for (const def of COLUMN_DEFS) {
      if (def.key !== "name" && !seen.has(def.key)) {
        // Seed split out of the old combined Seed/Peery column: it belongs
        // next to Peery, not at the end of a stored layout.
        const peersAt = def.key === "seeds" ? order.indexOf("peers") : -1;
        if (peersAt >= 0) order.splice(peersAt, 0, def.key);
        else order.push(def.key);
      }
    }
    state.order = ["name", ...order];
  }
  if (Array.isArray(stored.hidden)) {
    state.hidden = [...new Set(stored.hidden.filter(isColumnKey))].filter(
      (key) => key !== "name",
    );
  }
  if (stored.widths && typeof stored.widths === "object") {
    for (const [key, value] of Object.entries(stored.widths)) {
      if (isColumnKey(key) && typeof value === "number" && Number.isFinite(value)) {
        const def = COLUMN_DEFS.find((item) => item.key === key);
        state.widths[key] = clampColumnWidth(value, def);
      }
    }
  }
  return state;
}

export function visibleColumns(state: ColumnState): ColumnDef[] {
  const hidden = new Set(state.hidden);
  return state.order
    .filter((key) => !hidden.has(key))
    .map((key) => COLUMN_DEFS.find((def) => def.key === key)!)
    .filter(Boolean);
}

export function columnWidth(state: ColumnState, def: ColumnDef): number {
  return state.widths[def.key] ?? def.defaultWidth;
}

/** Moves a column to a position in the full order; the name column stays first. */
export function moveColumn(state: ColumnState, key: ColumnKey, toIndex: number): ColumnState {
  if (key === "name") return state;
  const order = state.order.filter((item) => item !== key);
  const target = Math.min(order.length, Math.max(1, toIndex));
  order.splice(target, 0, key);
  return { ...state, order };
}

export function toggleColumn(state: ColumnState, key: ColumnKey): ColumnState {
  if (key === "name") return state;
  const hidden = state.hidden.includes(key)
    ? state.hidden.filter((item) => item !== key)
    : [...state.hidden, key];
  return { ...state, hidden };
}
