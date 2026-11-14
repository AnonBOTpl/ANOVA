<script setup lang="ts">
import { computed, onUnmounted, ref } from "vue";
import { formatBytes } from "../format";
import {
  buildFileTree,
  defaultSelection,
  folderSelectionState,
  indicesForRows,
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
}>();
const emit = defineEmits<{ (event: "update:selected", selected: number[]): void }>();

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
  if (target.closest("input, button")) return;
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

  const next = new Set(state.additive ? state.base : []);
  for (const element of list.querySelectorAll<HTMLElement>("[data-row-key]")) {
    const row = element.getBoundingClientRect();
    if (row.right >= left && row.left <= right && row.bottom >= top && row.top <= bottom) {
      const key = element.dataset.rowKey;
      if (key) next.add(key);
    }
  }
  highlighted.value = next;
}

function finishTreeDrag(): void {
  treeDrag = null;
  marquee.value = null;
  document.body.classList.remove("marquee-select");
}

function onTreePointerUp(event: PointerEvent): void {
  const state = treeDrag;
  const list = treeList.value;
  if (!state || !list || state.pointerId !== event.pointerId) return;
  finishTreeDrag();
  if (list.hasPointerCapture(event.pointerId)) list.releasePointerCapture(event.pointerId);
  if (state.moved) return;
  if (state.rowKey) {
    const row = tree.value.find((entry) => entry.key === state.rowKey);
    if (row) selectRow(row, event.ctrlKey || event.metaKey);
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

onUnmounted(finishTreeDrag);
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
    >
      <div class="tree-head" role="presentation">
        <span></span>
        <span></span>
        <button type="button" class="tree-sort" @click="sortBy('name')">
          Nazwa<span v-if="treeSort.key === 'name'" class="sort-arrow">{{
            treeSort.direction === "asc" ? "▲" : "▼"
          }}</span>
        </button>
        <button type="button" class="tree-sort num" @click="sortBy('size')">
          Rozmiar<span v-if="treeSort.key === 'size'" class="sort-arrow">{{
            treeSort.direction === "asc" ? "▲" : "▼"
          }}</span>
        </button>
      </div>

      <div
        v-for="row in visibleTree"
        :key="row.key"
        :data-row-key="row.key"
        :class="['tree-row', { 'row-selected': isHighlighted(row) }]"
        role="treeitem"
        :aria-level="row.depth + 1"
        :aria-selected="isHighlighted(row)"
        :style="{ paddingLeft: `${8 + row.depth * 14}px` }"
      >
        <button
          v-if="row.folder"
          type="button"
          class="twisty"
          :aria-expanded="!isCollapsed(row)"
          :aria-label="`${isCollapsed(row) ? 'Rozwiń' : 'Zwiń'} ${row.name}`"
          @click.stop="toggleCollapse(row)"
        >
          {{ isCollapsed(row) ? "▸" : "▾" }}
        </button>
        <span v-else class="twisty" aria-hidden="true"></span>
        <input
          type="checkbox"
          :checked="
            row.folder
              ? folderSelectionState(row, selected) === 'all'
              : selected.includes(row.indices[0])
          "
          :indeterminate.prop="row.folder && folderSelectionState(row, selected) === 'partial'"
          :disabled="disabled"
          :aria-label="row.name"
          @click.stop
          @change="applyCheckbox(row, ($event.target as HTMLInputElement).checked)"
        />
        <span class="tree-name" :title="row.name">
          {{ row.name }}<span v-if="row.folder" class="tree-count"> · {{ row.indices.length }}</span>
        </span>
        <span class="num">{{ formatBytes(row.size) }}</span>
      </div>

      <div v-if="marquee" class="marquee" :style="marquee" aria-hidden="true"></div>
    </div>

    <div class="tree-actions">
      <button type="button" :disabled="disabled" @click="selectAll">Zaznacz wszystko</button>
      <button type="button" :disabled="disabled" @click="selectNone">Odznacz wszystko</button>
      <span class="spacer"></span>
      <span class="hint">wiersze: {{ highlighted.size }} · przeciągnij lub Ctrl+klik</span>
    </div>
  </div>
</template>
