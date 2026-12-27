<script setup lang="ts">
import { t } from "../i18n";
import { computed, onMounted, onUnmounted, ref } from "vue";
import { formatBytes } from "../format";
import {
  buildFileTree,
  defaultSelection,
  folderSelectionState,
  indicesForRows,
  priorityLabel,
  toggleIndices,
  visibleTreeRows,
  type TreeRow,
  type TreeSort,
} from "../file-tree";
import type { FileDto } from "../types";

const props = defineProps<{
  files: FileDto[];
  selected: number[];
  disabled?: boolean;
  /** The details panel starts with every folder closed, like the add dialog. */
  defaultCollapsed?: boolean;
  /**
   * Details-panel mode: priority/progress columns, right-click menu,
   * double-click opens. The add dialog stays a plain picker.
   */
  priorities?: boolean;
}>();
const emit = defineEmits<{
  (event: "update:selected", selected: number[]): void;
  (event: "priority", indices: number[], priority: number): void;
  (event: "open", row: TreeRow, reveal: boolean): void;
}>();

const highlighted = ref<Set<string>>(new Set());
const treeSort = ref<TreeSort>({ key: "name", direction: "asc" });
const treeList = ref<HTMLElement | null>(null);
const marquee = ref<{ left: number; top: number; width: number; height: number } | null>(null);

const tree = computed(() => buildFileTree(props.files, treeSort.value));
const collapsed = ref<Set<string>>(
  new Set(
    props.defaultCollapsed
      ? tree.value.filter((row) => row.folder).map((row) => row.key)
      : [],
  ),
);
const visibleTree = computed(() => visibleTreeRows(tree.value, collapsed.value));
const selectedSet = computed(() => new Set(props.selected));

/* Virtualized rows: a 9000-file torrent rendered every row and froze the
 * whole UI. Only the rows inside the viewport (plus overscan) exist in
 * the DOM; spacers keep the scrollbar honest. Row height is fixed in CSS. */
const ROW_HEIGHT = 22;
const HEAD_HEIGHT = 23;
const OVERSCAN = 12;
const scrollTop = ref(0);
const viewportHeight = ref(320);

function onTreeScroll(): void {
  const list = treeList.value;
  if (!list) return;
  scrollTop.value = list.scrollTop;
  viewportHeight.value = list.clientHeight;
}

const windowStart = computed(() =>
  Math.max(0, Math.floor(Math.max(0, scrollTop.value - HEAD_HEIGHT) / ROW_HEIGHT) - OVERSCAN),
);
const windowEnd = computed(() =>
  Math.min(
    visibleTree.value.length,
    Math.ceil(Math.max(0, scrollTop.value - HEAD_HEIGHT + viewportHeight.value) / ROW_HEIGHT) +
      OVERSCAN,
  ),
);
const windowRows = computed(() => visibleTree.value.slice(windowStart.value, windowEnd.value));
const topSpacer = computed(() => windowStart.value * ROW_HEIGHT);
const bottomSpacer = computed(() => (visibleTree.value.length - windowEnd.value) * ROW_HEIGHT);

/* ------------------------------------------------------------------ */
/* Columns: one rule for the whole app — exact widths anchored left,   */
/* headers and values left-aligned, dragging a right edge moves only   */
/* that edge and later columns shift with it.                          */
/* ------------------------------------------------------------------ */

type FileColumnKey = "size" | "progress" | "percent" | "priority";
const FILE_COLUMN_KEYS: FileColumnKey[] = ["size", "progress", "percent", "priority"];
const FILE_COLUMN_LABELS: Record<FileColumnKey, string> = {
  size: t("Rozmiar"),
  percent: "%",
  progress: t("Postęp"),
  priority: t("Priorytet"),
};
const FILE_COLUMN_DEFAULTS: Record<FileColumnKey, number> = {
  size: 110,
  progress: 130,
  percent: 56,
  priority: 120,
};
const FILE_COLUMNS_KEY = "anova.file-columns-v2";

interface FileColumnState {
  order: FileColumnKey[];
  widths: Partial<Record<FileColumnKey, number>>;
  hidden: FileColumnKey[];
  nameWidth: number;
}

function loadFileColumns(): FileColumnState {
  const fallback: FileColumnState = {
    order: [...FILE_COLUMN_KEYS],
    widths: {},
    hidden: [],
    nameWidth: 560,
  };
  try {
    const raw = localStorage.getItem(FILE_COLUMNS_KEY);
    if (!raw) return fallback;
    const parsed = JSON.parse(raw) as Partial<FileColumnState>;
    const order = (parsed.order ?? []).filter((key) => FILE_COLUMN_KEYS.includes(key));
    for (const key of FILE_COLUMN_KEYS) {
      if (order.includes(key)) continue;
      // A column added in a newer version lands at its default place,
      // not at the end of a layout saved before it existed.
      const at = FILE_COLUMN_KEYS.indexOf(key);
      order.splice(Math.min(at, order.length), 0, key);
    }
    return {
      order,
      widths: parsed.widths ?? {},
      hidden: (parsed.hidden ?? []).filter((key) => FILE_COLUMN_KEYS.includes(key)),
      nameWidth: Math.min(900, Math.max(220, parsed.nameWidth ?? 560)),
    };
  } catch {
    return fallback;
  }
}

const fileColumns = ref<FileColumnState>(loadFileColumns());

function storeFileColumns(): void {
  try {
    localStorage.setItem(FILE_COLUMNS_KEY, JSON.stringify(fileColumns.value));
  } catch {
    // Layout persistence is best-effort.
  }
}

const visibleFileColumns = computed(() =>
  fileColumns.value.order.filter((key) => !fileColumns.value.hidden.includes(key)),
);

function fileColumnWidth(key: FileColumnKey): number {
  return fileColumns.value.widths[key] ?? FILE_COLUMN_DEFAULTS[key];
}

const gridTemplate = computed(() => {
  if (!props.priorities) return "16px 18px minmax(0, 1fr) 90px";
  const parts = ["16px", "18px", `${fileColumns.value.nameWidth}px`];
  for (const key of visibleFileColumns.value) parts.push(`${fileColumnWidth(key)}px`);
  return parts.join(" ");
});

const tableWidth = computed(() => {
  if (!props.priorities) return undefined;
  const total =
    16 + 18 + fileColumns.value.nameWidth +
    visibleFileColumns.value.reduce((sum, key) => sum + fileColumnWidth(key), 0) +
    6 * (2 + visibleFileColumns.value.length);
  return `${total}px`;
});

function onNameCellPointerDown(event: PointerEvent): void {
  const cell = event.currentTarget as HTMLElement;
  const rect = cell.getBoundingClientRect();
  if (event.clientX >= rect.right - 16) startNameResize(event);
}

function startNameResize(event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  event.stopPropagation();
  const startX = event.clientX;
  const startWidth = fileColumns.value.nameWidth;
  const move = (moveEvent: PointerEvent): void => {
    fileColumns.value = {
      ...fileColumns.value,
      nameWidth: Math.min(900, Math.max(220, startWidth + moveEvent.clientX - startX)),
    };
  };
  const finish = (): void => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", finish);
    storeFileColumns();
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", finish);
}

function onHeadMouseMove(event: MouseEvent): void {
  const cell = event.currentTarget as HTMLElement;
  const box = cell.getBoundingClientRect();
  document.body.style.cursor = event.clientX >= box.right - 16 ? "ew-resize" : "";
}

function onHeadMouseLeave(): void {
  document.body.style.cursor = "";
}

function onHeadCellPointerDown(key: FileColumnKey, event: PointerEvent): void {
  const cell = event.currentTarget as HTMLElement;
  const rect = cell.getBoundingClientRect();
  if (event.clientX >= rect.right - 16) startFileResize(key, event);
}

function startFileResize(key: FileColumnKey, event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  event.stopPropagation();
  const startX = event.clientX;
  const startWidth = fileColumnWidth(key);
  const move = (moveEvent: PointerEvent): void => {
    fileColumns.value = {
      ...fileColumns.value,
      widths: {
        ...fileColumns.value.widths,
        [key]: Math.min(600, Math.max(56, startWidth + moveEvent.clientX - startX)),
      },
    };
  };
  const finish = (): void => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", finish);
    storeFileColumns();
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", finish);
}

let dragColumn: FileColumnKey | null = null;

function onColumnDragStart(key: FileColumnKey, event: DragEvent): void {
  dragColumn = key;
  event.dataTransfer?.setData("text/plain", key);
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
}

function onColumnDrop(target: FileColumnKey): void {
  if (!dragColumn || dragColumn === target) return;
  const order = [...fileColumns.value.order];
  const from = order.indexOf(dragColumn);
  const to = order.indexOf(target);
  order.splice(from, 1);
  order.splice(to, 0, dragColumn);
  fileColumns.value = { ...fileColumns.value, order };
  dragColumn = null;
  storeFileColumns();
}

function toggleFileColumn(key: FileColumnKey): void {
  const hidden = fileColumns.value.hidden.includes(key)
    ? fileColumns.value.hidden.filter((item) => item !== key)
    : [...fileColumns.value.hidden, key];
  fileColumns.value = { ...fileColumns.value, hidden };
  storeFileColumns();
}

function resetFileColumns(): void {
  fileColumns.value = { order: [...FILE_COLUMN_KEYS], widths: {}, hidden: [], nameWidth: 560 };
  storeFileColumns();
  closeMenus();
}

/* ------------------------------------------------------------------ */
/* Menus                                                               */
/* ------------------------------------------------------------------ */

const rowMenu = ref<{ x: number; y: number; row: TreeRow } | null>(null);
const columnMenu = ref<{ x: number; y: number } | null>(null);

function closeMenus(): void {
  rowMenu.value = null;
  columnMenu.value = null;
}

function onWindowPointerDown(event: PointerEvent): void {
  const target = event.target as HTMLElement;
  if (!target.closest(".context-menu")) closeMenus();
}

function onWindowKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape") closeMenus();
}

onMounted(() => {
  window.addEventListener("pointerdown", onWindowPointerDown);
  window.addEventListener("keydown", onWindowKeydown);
});
onUnmounted(() => {
  window.removeEventListener("pointerdown", onWindowPointerDown);
  window.removeEventListener("keydown", onWindowKeydown);
  finishTreeDrag();
});

function menuPosition(event: MouseEvent): { x: number; y: number } {
  return {
    x: Math.min(event.clientX, window.innerWidth - 230),
    y: Math.min(event.clientY, window.innerHeight - 260),
  };
}

function onRowContextMenu(row: TreeRow, event: MouseEvent): void {
  if (!props.priorities) return;
  event.preventDefault();
  if (!highlighted.value.has(row.key)) highlighted.value = new Set([row.key]);
  columnMenu.value = null;
  rowMenu.value = { ...menuPosition(event), row };
}

function onHeadContextMenu(event: MouseEvent): void {
  if (!props.priorities) return;
  event.preventDefault();
  rowMenu.value = null;
  columnMenu.value = menuPosition(event);
}

function menuIndices(row: TreeRow): number[] {
  return highlighted.value.has(row.key)
    ? indicesForRows(tree.value, highlighted.value)
    : row.indices;
}

function applyPriority(priority: number): void {
  const menu = rowMenu.value;
  closeMenus();
  if (menu) emit("priority", menuIndices(menu.row), priority);
}

function applyOpen(reveal: boolean): void {
  const menu = rowMenu.value;
  closeMenus();
  if (menu) emit("open", menu.row, reveal);
}

function onRowDoubleClick(row: TreeRow): void {
  if (props.priorities) emit("open", row, false);
}

/** Owned ranges as permyriad segments; a handful of spans per row instead
 * of 100 bucket spans (300 files meant 30k DOM nodes re-rendered per poll). */
function progressSegments(row: TreeRow): { left: string; width: string }[] {
  const fallback = row.size > 0 ? Math.min(10_000, (row.downloaded / row.size) * 10_000) : 10_000;
  const ranges = row.pieces.length > 0 ? row.pieces : [[0, fallback] as [number, number]];
  return ranges
    .filter(([from, to]) => to > from)
    .map(([from, to]) => ({ left: `${from / 100}%`, width: `${(to - from) / 100}%` }));
}

/** Percent text: one decimal below 10%, so 1.9% does not read as 1%. */
function progressPercentLabel(row: TreeRow): string {
  if (row.size <= 0) return "100%";
  const percent = Math.min(100, (row.downloaded / row.size) * 100);
  const digits = percent < 10 ? 1 : 0;
  return `${percent.toLocaleString("pl-PL", {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  })}%`;
}

/* ------------------------------------------------------------------ */
/* Selection                                                           */
/* ------------------------------------------------------------------ */

interface TreeDrag {
  pointerId: number;
  startX: number;
  startY: number;
  rowKey: string | null;
  additive: boolean;
  moved: boolean;
  base: Set<string>;
}
let treeDrag: TreeDrag | null = null;

function commit(next: number[]): void {
  if (!props.disabled) emit("update:selected", next);
}

function isCollapsed(row: TreeRow): boolean {
  return collapsed.value.has(row.key);
}

function toggleCollapse(row: TreeRow): void {
  const next = new Set(collapsed.value);
  if (next.has(row.key)) next.delete(row.key);
  else next.add(row.key);
  collapsed.value = next;
}

function sortBy(key: TreeSort["key"]): void {
  const current = treeSort.value;
  treeSort.value = {
    key,
    direction: current.key === key && current.direction === "asc" ? "desc" : "asc",
  };
}

function isHighlighted(row: TreeRow): boolean {
  return highlighted.value.has(row.key);
}

function selectRow(row: TreeRow, additive: boolean): void {
  const next = new Set(additive ? highlighted.value : []);
  if (additive && next.has(row.key)) next.delete(row.key);
  else next.add(row.key);
  highlighted.value = next;
}

function applyCheckbox(row: TreeRow, checked: boolean): void {
  const group = highlighted.value.has(row.key)
    ? indicesForRows(tree.value, highlighted.value)
    : row.indices;
  commit(toggleIndices(props.selected, group, checked));
}

function onTreePointerDown(event: PointerEvent): void {
  if (props.disabled || event.button !== 0) return;
  const list = treeList.value;
  if (!list) return;
  const target = event.target as HTMLElement;
  if (target.closest("input, button, .column-grip")) return;
  const box = list.getBoundingClientRect();
  if (event.clientX >= box.left + list.clientWidth || event.clientY >= box.top + list.clientHeight) {
    return;
  }
  treeDrag = {
    pointerId: event.pointerId,
    startX: event.clientX,
    startY: event.clientY,
    rowKey: target.closest<HTMLElement>("[data-row-key]")?.dataset.rowKey ?? null,
    additive: event.ctrlKey || event.metaKey,
    moved: false,
    base: new Set(highlighted.value),
  };
  list.setPointerCapture(event.pointerId);
}

function onTreePointerMove(event: PointerEvent): void {
  const state = treeDrag;
  const list = treeList.value;
  if (!state || !list || state.pointerId !== event.pointerId) return;
  const dx = event.clientX - state.startX;
  const dy = event.clientY - state.startY;
  if (!state.moved && Math.hypot(dx, dy) < 4) return;
  state.moved = true;
  document.body.classList.add("marquee-select");

  const box = list.getBoundingClientRect();
  const left = Math.min(state.startX, event.clientX);
  const top = Math.min(state.startY, event.clientY);
  const right = Math.max(state.startX, event.clientX);
  const bottom = Math.max(state.startY, event.clientY);
  marquee.value = {
    left: left - box.left + list.scrollLeft,
    top: top - box.top + list.scrollTop,
    width: right - left,
    height: bottom - top,
  };

  // Rows are virtualized, so the marquee resolves by index math instead
  // of querying row elements (most of them do not exist in the DOM).
  if (event.clientY < box.top + 24) list.scrollTop -= 18;
  else if (event.clientY > box.bottom - 24) list.scrollTop += 18;
  const contentTop = top - box.top + list.scrollTop - HEAD_HEIGHT;
  const contentBottom = bottom - box.top + list.scrollTop - HEAD_HEIGHT;
  const from = Math.max(0, Math.floor(contentTop / ROW_HEIGHT));
  const to = Math.min(visibleTree.value.length - 1, Math.floor(contentBottom / ROW_HEIGHT));
  const next = new Set(state.additive ? state.base : []);
  for (let index = from; index <= to; index += 1) next.add(visibleTree.value[index].key);
  highlighted.value = next;
}

function finishTreeDrag(): void {
  treeDrag = null;
  marquee.value = null;
  document.body.classList.remove("marquee-select");
}

let lastRowClick: { key: string; time: number } | null = null;

function onTreePointerUp(event: PointerEvent): void {
  const state = treeDrag;
  const list = treeList.value;
  if (!state || !list || state.pointerId !== event.pointerId) return;
  finishTreeDrag();
  if (list.hasPointerCapture(event.pointerId)) list.releasePointerCapture(event.pointerId);
  if (state.moved) return;
  if (state.rowKey) {
    const row = tree.value.find((entry) => entry.key === state.rowKey);
    if (row) {
      selectRow(row, event.ctrlKey || event.metaKey);
      // Pointer capture on the list retargets the native dblclick away
      // from the row, so a double click is detected here instead.
      const now = performance.now();
      if (
        props.priorities &&
        lastRowClick?.key === row.key &&
        now - lastRowClick.time < 400
      ) {
        lastRowClick = null;
        emit("open", row, false);
      } else {
        lastRowClick = { key: row.key, time: now };
      }
    }
  } else {
    highlighted.value = new Set();
  }
}

function onTreePointerCancel(event: PointerEvent): void {
  if (!treeDrag || treeDrag.pointerId !== event.pointerId) return;
  finishTreeDrag();
}

function selectAll(): void {
  commit(defaultSelection(props.files));
}

function selectNone(): void {
  commit([]);
}
</script>

<template>
  <div>
    <div
      ref="treeList"
      class="file-tree"
      role="tree"
      aria-label="Pliki torrenta"
      @pointerdown="onTreePointerDown"
      @pointermove="onTreePointerMove"
      @pointerup="onTreePointerUp"
      @pointercancel="onTreePointerCancel"
      @scroll="onTreeScroll"
    >
      <div
        class="tree-head"
        role="presentation"
        :style="{ gridTemplateColumns: gridTemplate, width: tableWidth }"
        @contextmenu="onHeadContextMenu"
      >
        <span></span>
        <span></span>
        <span class="tree-head-name" @pointerdown="onNameCellPointerDown" @mousemove="onHeadMouseMove" @mouseleave="onHeadMouseLeave">
          <button type="button" class="tree-sort" @click="sortBy('name')">{{ t("Nazwa") }}<span v-if="treeSort.key === 'name'" class="sort-arrow">{{
              treeSort.direction === "asc" ? "↑" : "↓"
            }}</span>
          </button>
          <button v-if="priorities" type="button" class="column-grip" :aria-label="t('Zmień szerokość kolumny Nazwa')" @pointerdown="startNameResize" />
        </span>
        <template v-if="priorities">
          <span
            v-for="key in visibleFileColumns"
            :key="key"
            class="tree-head-cell"
            @dragover.prevent
            @drop="onColumnDrop(key)"
            @pointerdown="onHeadCellPointerDown(key, $event)"
            @mousemove="onHeadMouseMove"
            @mouseleave="onHeadMouseLeave"
          >
            <button
              type="button"
              class="tree-sort"
              draggable="true"
              @dragstart="onColumnDragStart(key, $event)"
              @click="sortBy(key)"
            >
              {{ FILE_COLUMN_LABELS[key]
              }}<span v-if="treeSort.key === key" class="sort-arrow">{{
                treeSort.direction === "asc" ? "↑" : "↓"
              }}</span>
            </button>
            <button type="button" class="column-grip" :aria-label="`${t('Zmień szerokość kolumny')} ${t(FILE_COLUMN_LABELS[key])}`" @pointerdown="startFileResize(key, $event)" />
          </span>
        </template>
        <button v-else type="button" class="tree-sort num" @click="sortBy('size')">{{ t("Rozmiar") }}<span v-if="treeSort.key === 'size'" class="sort-arrow">{{
            treeSort.direction === "asc" ? "↑" : "↓"
          }}</span>
        </button>
      </div>

      <div v-if="topSpacer > 0" :style="{ height: `${topSpacer}px` }" aria-hidden="true"></div>
      <div
        v-for="row in windowRows"
        :key="row.key"
        :data-row-key="row.key"
        :class="['tree-row', { 'row-selected': isHighlighted(row) }]"
        role="treeitem"
        :aria-level="row.depth + 1"
        :aria-selected="isHighlighted(row)"
        :style="{ gridTemplateColumns: gridTemplate, width: tableWidth }"
        @contextmenu="onRowContextMenu(row, $event)"
        @dblclick="onRowDoubleClick(row)"
      >
        <button
          v-if="row.folder"
          type="button"
          class="twisty"
          :aria-expanded="!isCollapsed(row)"
          :aria-label="`${isCollapsed(row) ? t('Rozwiń') : t('Zwiń')} ${row.name}`"
          @click.stop="toggleCollapse(row)"
        >
          {{ isCollapsed(row) ? "▸" : "▾" }}
        </button>
        <span v-else class="twisty" aria-hidden="true"></span>
        <input
          type="checkbox"
          :checked="
            row.folder
              ? folderSelectionState(row, selectedSet) === 'all'
              : selectedSet.has(row.indices[0])
          "
          :indeterminate.prop="row.folder && folderSelectionState(row, selectedSet) === 'partial'"
          :disabled="disabled"
          :aria-label="row.name"
          @click.stop
          @change="applyCheckbox(row, ($event.target as HTMLInputElement).checked)"
        />
        <span class="tree-name" :title="row.path" :style="{ paddingLeft: `${row.depth * 14}px` }">
          {{ row.name }}<span v-if="row.folder" class="tree-count"> · {{ row.indices.length }}</span>
        </span>
        <template v-if="priorities">
          <template v-for="key in visibleFileColumns" :key="key">
            <span v-if="key === 'size'" class="num">{{ formatBytes(row.size) }}</span>
            <span v-else-if="key === 'progress'" class="file-progress">
              <span class="file-progress-bar">
                <span
                  v-for="(segment, index) in progressSegments(row)"
                  :key="index"
                  class="segment"
                  :style="segment"
                ></span>
              </span>
            </span>
            <span v-else-if="key === 'percent'" class="num">{{ progressPercentLabel(row) }}</span>
            <span v-else>{{ t(priorityLabel(row.priority)) }}</span>
          </template>
        </template>
        <span v-else class="num">{{ formatBytes(row.size) }}</span>
      </div>

      <div v-if="bottomSpacer > 0" :style="{ height: `${bottomSpacer}px` }" aria-hidden="true"></div>
      <div v-if="marquee" class="marquee" :style="marquee" aria-hidden="true"></div>
    </div>

    <div class="tree-actions">
      <button type="button" :disabled="disabled" @click="selectAll">{{ t("Zaznacz wszystko") }}</button>
      <button type="button" :disabled="disabled" @click="selectNone">{{ t("Odznacz wszystko") }}</button>
      <span class="spacer"></span>
      <span class="hint">{{ t("wiersze") }}: {{ highlighted.size }} · {{ t("przeciągnij lub Ctrl+klik") }}</span>
    </div>

    <div
      v-if="rowMenu"
      class="context-menu"
      :style="{ left: `${rowMenu.x}px`, top: `${rowMenu.y}px` }"
      role="menu"
    >
      <button type="button" @click="applyOpen(false)">{{ t("Otwórz") }}</button>
      <button type="button" @click="applyOpen(true)">{{ t("Pokaż w Eksploratorze") }}</button>
      <div class="menu-sep"></div>
      <button type="button" @click="applyPriority(7)">{{ t("Wysoki") }}</button>
      <button type="button" @click="applyPriority(4)">{{ t("Normalny") }}</button>
      <button type="button" @click="applyPriority(1)">{{ t("Niski") }}</button>
      <button type="button" @click="applyPriority(0)">{{ t("Nie pobieraj") }}</button>
    </div>

    <div
      v-if="columnMenu"
      class="context-menu"
      :style="{ left: `${columnMenu.x}px`, top: `${columnMenu.y}px` }"
      role="menu"
    >
      <button v-for="key in FILE_COLUMN_KEYS" :key="key" type="button" @click="toggleFileColumn(key)">
        {{ fileColumns.hidden.includes(key) ? "☐" : "☑" }} {{ FILE_COLUMN_LABELS[key] }}
      </button>
      <div class="menu-sep"></div>
      <button type="button" @click="resetFileColumns">{{ t("Przywróć domyślne") }}</button>
    </div>
  </div>
</template>
