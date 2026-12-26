<script setup lang="ts">
import { t } from "../i18n";
import { computed, onBeforeUnmount, ref } from "vue";
import {
  formatBytes,
  formatSpeed,
  progressLabel,
  progressWidth,
  taskStateLabel,
  stateTone,
  taskMeta,
  taskTitle,
} from "../format";
import {
  COLUMN_DEFS,
  clampColumnWidth,
  columnWidth,
  defaultColumnState,
  moveColumn,
  sanitizeColumnState,
  toggleColumn,
  visibleColumns,
  type ColumnDef,
  type ColumnKey,
  type ColumnState,
} from "../task-columns";
import { sortTasks, type SortDirection, type TaskSortKey } from "../task-filter";
import {
  idsInMarquee,
  type ClickModifiers,
  type Rect,
  type SelectionState,
} from "../task-selection";
import type { TaskDto } from "../types";

const props = defineProps<{
  tasks: TaskDto[];
  total: number;
  selectedIds: string[];
  activeId: string | null;
}>();

const emit = defineEmits<{
  (event: "rowClick", taskId: string, orderedIds: string[], modifiers: ClickModifiers): void;
  (event: "marquee", hitIds: string[], base: SelectionState, additive: boolean): void;
  (event: "menu", taskId: string, x: number, y: number): void;
  (event: "openFolder", taskId: string): void;
}>();

// v3 stores order + visibility + widths; v2 stored widths only.
const STORAGE_KEY = "anova.task-columns-v5";
const LEGACY_WIDTHS_KEY = "anova.task-columns-v2";

const columns = ref<ColumnState>(readStored());
const sortKey = ref<TaskSortKey | null>(null);
const sortDirection = ref<SortDirection>("asc");
const menu = ref<{ x: number; y: number } | null>(null);
const dragKey = ref<ColumnKey | null>(null);
const dropIndex = ref<number | null>(null);
let suppressClick = false;
let resizing = false;

const visible = computed(() => visibleColumns(columns.value));

// Every column is exact and the table anchors left: dragging a right
// edge moves only that edge, later columns shift with it, and spare
// width stays empty on the right. One rule for the whole app.
const gridTemplate = computed(() =>
  visible.value
    .map((def) => `${columnWidth(columns.value, def) ?? def.defaultWidth}px`)
    .join(" "),
);

const sortedTasks = computed(() =>
  sortKey.value ? sortTasks(props.tasks, sortKey.value, sortDirection.value) : props.tasks,
);

function readStored(): ColumnState {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (raw) return sanitizeColumnState(JSON.parse(raw));
    const legacy = window.localStorage.getItem(LEGACY_WIDTHS_KEY);
    if (legacy) return sanitizeColumnState({ widths: JSON.parse(legacy) });
  } catch {
    // A broken cache falls back to the defaults; not worth a message.
  }
  return defaultColumnState();
}

function store(): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(columns.value));
  } catch {
    // The layout still holds for this session.
  }
}

function toggleSort(key: TaskSortKey): void {
  if (suppressClick) {
    suppressClick = false;
    return;
  }
  if (sortKey.value === key) {
    sortDirection.value = sortDirection.value === "asc" ? "desc" : "asc";
  } else {
    sortKey.value = key;
    sortDirection.value = "asc";
  }
}

function ariaSort(key: TaskSortKey): "none" | "ascending" | "descending" {
  if (sortKey.value !== key) return "none";
  return sortDirection.value === "asc" ? "ascending" : "descending";
}

/** Dragging the grip on a header's right edge resizes that column. */
function startResize(def: ColumnDef, event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  const startX = event.clientX;
  const startWidth = columnWidth(columns.value, def) ?? def.defaultWidth;
  resizing = true;
  document.body.classList.add("column-resize");

  const move = (moveEvent: PointerEvent): void => {
    columns.value = {
      ...columns.value,
      widths: {
        ...columns.value.widths,
        [def.key]: clampColumnWidth(startWidth + moveEvent.clientX - startX, def),
      },
    };
  };
  const finish = (): void => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", finish);
    window.removeEventListener("pointercancel", finish);
    document.body.classList.remove("column-resize");
    // The release click lands on whatever header is under the pointer; it
    // must not sort or start a reorder of that column.
    suppressClick = true;
    window.setTimeout(() => {
      resizing = false;
      suppressClick = false;
    }, 0);
    store();
  };

  // Window listeners, not pointer capture on the 6px grip: the drag keeps
  // working wherever the pointer goes, synthetic or real.
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", finish);
  window.addEventListener("pointercancel", finish);
}

/**
 * Dragging a header sideways reorders columns. A plain click still sorts:
 * the drag only starts after a few pixels of movement, and the click that
 * ends a real drag is suppressed. The name column never moves.
 */
function startReorder(def: ColumnDef, event: PointerEvent): void {
  if (event.button !== 0 || def.key === "name" || resizing) return;
  const header = event.currentTarget as HTMLElement;
  const row = header.parentElement;
  if (!row) return;
  const startX = event.clientX;
  let dragging = false;

  const insertionIndex = (clientX: number): number => {
    const cells = [...row.children] as HTMLElement[];
    for (let index = 1; index < cells.length; index += 1) {
      const rect = cells[index].getBoundingClientRect();
      if (clientX < rect.left + rect.width / 2) return index;
    }
    return cells.length;
  };

  const move = (moveEvent: PointerEvent): void => {
    if (!dragging && Math.abs(moveEvent.clientX - startX) < 6) return;
    if (!dragging) {
      dragging = true;
      dragKey.value = def.key;
      header.setPointerCapture(event.pointerId);
      document.body.classList.add("column-drag");
    }
    dropIndex.value = insertionIndex(moveEvent.clientX);
  };
  const finish = (finishEvent: PointerEvent): void => {
    header.removeEventListener("pointermove", move);
    header.removeEventListener("pointerup", finish);
    header.removeEventListener("pointercancel", finish);
    document.body.classList.remove("column-drag");
    if (dragging) {
      suppressClick = true;
      const visibleIndex = insertionIndex(finishEvent.clientX);
      const targetKey = visible.value[visibleIndex]?.key;
      const orderIndex = targetKey
        ? columns.value.order.indexOf(targetKey)
        : columns.value.order.length;
      columns.value = moveColumn(columns.value, def.key, orderIndex);
      store();
    }
    dragKey.value = null;
    dropIndex.value = null;
  };

  header.addEventListener("pointermove", move);
  header.addEventListener("pointerup", finish);
  header.addEventListener("pointercancel", finish);
}

function openMenu(event: MouseEvent): void {
  menu.value = {
    x: Math.min(event.clientX, window.innerWidth - 250),
    y: Math.min(event.clientY, window.innerHeight - 380),
  };
  document.addEventListener("pointerdown", closeMenuOutside, true);
  document.addEventListener("keydown", closeMenuEscape, true);
}

function closeMenu(): void {
  menu.value = null;
  document.removeEventListener("pointerdown", closeMenuOutside, true);
  document.removeEventListener("keydown", closeMenuEscape, true);
}

function closeMenuOutside(event: PointerEvent): void {
  if (!(event.target as HTMLElement).closest(".column-menu")) closeMenu();
}

function closeMenuEscape(event: KeyboardEvent): void {
  if (event.key === "Escape") closeMenu();
}

function toggle(def: ColumnDef): void {
  columns.value = toggleColumn(columns.value, def.key);
  store();
}

function resetColumns(): void {
  columns.value = defaultColumnState();
  store();
  closeMenu();
}

const scrollEl = ref<HTMLElement | null>(null);
const marquee = ref<Rect | null>(null);
let suppressRowClick = false;

function onRowClick(taskId: string, event: MouseEvent): void {
  if (suppressRowClick) {
    suppressRowClick = false;
    return;
  }
  emit(
    "rowClick",
    taskId,
    sortedTasks.value.map((task) => task.taskId),
    { ctrl: event.ctrlKey || event.metaKey, shift: event.shiftKey },
  );
}

function onRowKey(taskId: string): void {
  emit(
    "rowClick",
    taskId,
    sortedTasks.value.map((task) => task.taskId),
    { ctrl: false, shift: false },
  );
}

/**
 * Dragging over the list draws a selection frame. Coordinates live in the
 * scroll container's content space, so the frame and the hit test stay
 * correct while the list scrolls (including the edge auto-scroll).
 */
function startMarquee(event: PointerEvent): void {
  const container = scrollEl.value;
  if (!container || event.button !== 0) return;
  const target = event.target as HTMLElement;
  if (target.closest(".row.head") || target.closest("button, input, select, textarea")) {
    return;
  }
  const additive = event.ctrlKey || event.metaKey;
  const base: SelectionState = {
    ids: [...props.selectedIds],
    active: props.activeId,
    anchor: props.activeId,
  };
  const start = toContent(container, event.clientX, event.clientY);
  let dragging = false;
  let lastX = event.clientX;
  let lastY = event.clientY;
  let scrollTimer: number | undefined;

  const update = (): void => {
    const current = toContent(container, lastX, lastY);
    const frame: Rect = {
      left: Math.min(start.x, current.x),
      right: Math.max(start.x, current.x),
      top: Math.min(start.y, current.y),
      bottom: Math.max(start.y, current.y),
    };
    marquee.value = frame;
    const rows = [...container.querySelectorAll<HTMLElement>(".row.task")].map((row) => {
      const rect = row.getBoundingClientRect();
      const topLeft = toContent(container, rect.left, rect.top);
      return {
        id: row.dataset.taskId ?? "",
        left: topLeft.x,
        top: topLeft.y,
        right: topLeft.x + rect.width,
        bottom: topLeft.y + rect.height,
      };
    });
    emit("marquee", idsInMarquee(rows, frame), base, additive);
  };

  const edgeScroll = (): void => {
    const rect = container.getBoundingClientRect();
    const edge = 28;
    if (lastY < rect.top + edge) container.scrollTop -= 18;
    else if (lastY > rect.bottom - edge) container.scrollTop += 18;
    else return;
    update();
  };

  const move = (moveEvent: PointerEvent): void => {
    lastX = moveEvent.clientX;
    lastY = moveEvent.clientY;
    if (!dragging) {
      if (Math.hypot(lastX - event.clientX, lastY - event.clientY) < 5) return;
      dragging = true;
      document.body.classList.add("marquee-select");
      scrollTimer = window.setInterval(edgeScroll, 50);
    }
    update();
  };
  const finish = (): void => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", finish);
    window.removeEventListener("pointercancel", finish);
    if (scrollTimer !== undefined) window.clearInterval(scrollTimer);
    document.body.classList.remove("marquee-select");
    marquee.value = null;
    if (dragging) {
      // The click that ends the drag must not collapse the selection.
      suppressRowClick = true;
      window.setTimeout(() => {
        suppressRowClick = false;
      }, 0);
    }
  };

  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", finish);
  window.addEventListener("pointercancel", finish);
}

function toContent(
  container: HTMLElement,
  clientX: number,
  clientY: number,
): { x: number; y: number } {
  const rect = container.getBoundingClientRect();
  return {
    x: clientX - rect.left + container.scrollLeft,
    y: clientY - rect.top + container.scrollTop,
  };
}

onBeforeUnmount(closeMenu);
</script>

<template>
  <section class="tasks" :aria-label="t('Zadania')">
    <div ref="scrollEl" class="table-scroll" @pointerdown="startMarquee">
    <div
      class="row head"
      role="row"
      :style="{ gridTemplateColumns: gridTemplate }"
      :title="t('Kliknij, aby sortować · przeciągnij, aby zmienić kolejność · prawy klik: widoczne kolumny')"
      @contextmenu.prevent="openMenu"
    >
      <div
        v-for="(def, index) in visible"
        :key="def.key"
        :class="[
          'sortable',
          {
            num: def.numeric,
            dragging: dragKey === def.key,
            'drop-before': dropIndex === index && dragKey !== def.key,
            'drop-after': dropIndex === visible.length && index === visible.length - 1 && dragKey !== def.key,
          },
        ]"
        role="columnheader"
        :aria-sort="ariaSort(def.key)"
        :title="def.title ? t(def.title) : `${t('Sortuj według')}: ${t(def.label)}`"
        @click="toggleSort(def.key)"
        @pointerdown="startReorder(def, $event)"
      >
        <template v-if="def.key === 'downRate' || def.key === 'upRate'">{{ t(def.label).replace(/[↓↑]\s*$/, "").trim() }} <span :class="def.key === 'downRate' ? 'head-arrow-down' : 'head-arrow-up'" aria-hidden="true">{{ def.key === 'downRate' ? "↓" : "↑" }}</span></template><template v-else>{{ t(def.label) }}</template><span
          v-if="sortKey === def.key"
          class="sort-arrow"
          aria-hidden="true"
        >{{ sortDirection === "asc" ? "▲" : "▼" }}</span>
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          :title="t('Przeciągnij, aby zmienić szerokość kolumny')"
          @pointerdown.stop="startResize(def, $event)"
          @click.stop
        ></span>
      </div>
    </div>
    <div class="body">
      <div
        v-for="task in sortedTasks"
        :key="task.taskId"
        :data-task-id="task.taskId"
        :class="[
          'row',
          'task',
          { selected: selectedIds.includes(task.taskId), active: task.taskId === activeId },
        ]"
        :style="{ gridTemplateColumns: gridTemplate }"
        role="row"
        tabindex="0"
        :aria-selected="selectedIds.includes(task.taskId)"
        @click="onRowClick(task.taskId, $event)"
        @dblclick="emit('openFolder', task.taskId)"
        @keydown.enter="onRowKey(task.taskId)"
        @keydown.space.prevent="onRowKey(task.taskId)"
        @contextmenu.prevent="emit('menu', task.taskId, $event.clientX, $event.clientY)"
      >
        <template v-for="def in visible" :key="def.key">
          <div
            v-if="def.key === 'name'"
            class="cell name"
            :title="`${taskTitle(task)}\n${task.savePath}`"
          >
            <span class="task-name">{{ taskTitle(task) }}</span>
            <span class="task-sub">
              <span :class="['dot', stateTone(task.state)]" aria-hidden="true"></span>
              <span class="task-meta">{{ taskMeta(task) }}</span>
            </span>
            <span
              :class="['track', stateTone(task.state)]"
              role="progressbar"
              :aria-valuenow="task.progress === null ? undefined : Math.round(task.progress * 100)"
              aria-valuemin="0"
              aria-valuemax="100"
              :aria-label="`${t('Postęp')}: ${progressLabel(task)}`"
            ><i :style="{ width: progressWidth(task) }"></i></span>
          </div>
          <div v-else-if="def.key === 'size'" class="cell num size">
            <span>{{ task.totalBytes ? formatBytes(task.totalBytes) : "—" }}</span>
            <small v-if="task.wantedBytes && task.wantedBytes !== task.totalBytes">
              {{ t("wybrane") }} {{ formatBytes(task.wantedBytes) }}
            </small>
          </div>
          <div v-else-if="def.key === 'progress'" class="cell num progress-value">
            {{ progressLabel(task) }}
          </div>
          <div v-else-if="def.key === 'state'" class="cell state">
            <span :class="['badge', stateTone(task.state)]"><i></i>{{ taskStateLabel(task) }}</span>
          </div>
          <div v-else-if="def.key === 'eta'" class="cell num">{{ task.wantedBytes ? formatBytes(Math.max(0, task.wantedBytes - task.wantedDoneBytes)) : "-" }}</div>
          <div v-else-if="def.key === 'downloaded'" class="cell num">
            {{ formatBytes(task.downloadedBytes) }}
          </div>
          <div v-else-if="def.key === 'uploaded'" class="cell num">
            {{ formatBytes(task.uploadedBytes) }}
          </div>
          <div
            v-else-if="def.key === 'downRate'"
            :class="['cell', 'num', 'rate-down', { active: task.downloadRate > 0 }]"
          >
            {{ formatSpeed(task.downloadRate) }}
          </div>
          <div
            v-else-if="def.key === 'upRate'"
            :class="['cell', 'num', 'rate-up', { active: task.uploadRate > 0 }]"
          >
            {{ formatSpeed(task.uploadRate) }}
          </div>
          <div v-else-if="def.key === 'seeds'" class="cell num">{{ task.seeds }}</div>
          <div v-else-if="def.key === 'peers'" class="cell num">{{ task.peers }}</div>
          <div v-else-if="def.key === 'leech'" class="cell num">{{ task.leechers }}</div>
        </template>
      </div>
      <div v-if="tasks.length === 0" class="empty">
        <span class="empty-mark" aria-hidden="true">A</span>
        <p class="empty-title">{{ total === 0 ? t("Brak zadań") : t("Nic tu nie ma") }}</p>
        <p class="empty-hint">
          {{
            total === 0
              ? t("Dodaj magnet albo plik .torrent przyciskiem Dodaj u góry.")
              : t("Żadne zadanie nie pasuje do tego filtra albo wyszukiwania.")
          }}
        </p>
      </div>
    </div>
    <div
      v-if="marquee"
      class="marquee task-marquee"
      :style="{
        left: `${marquee.left}px`,
        top: `${marquee.top}px`,
        width: `${marquee.right - marquee.left}px`,
        height: `${marquee.bottom - marquee.top}px`,
      }"
      aria-hidden="true"
    ></div>
    </div>

    <div
      v-if="menu"
      class="context-menu column-menu"
      role="menu"
      aria-label="Widoczne kolumny"
      :style="{ left: `${menu.x}px`, top: `${menu.y}px` }"
    >
      <button
        v-for="def in COLUMN_DEFS"
        :key="def.key"
        type="button"
        role="menuitemcheckbox"
        :aria-checked="!columns.hidden.includes(def.key)"
        :disabled="def.key === 'name'"
        @click="toggle(def)"
      >
        <span class="menu-check" aria-hidden="true">
          {{ columns.hidden.includes(def.key) ? "" : "✓" }}
        </span>
        {{ t(def.label) }}
      </button>
      <div class="menu-sep"></div>
      <button type="button" @click="resetColumns">
        <span class="menu-check" aria-hidden="true"></span>{{ t("Przywróć domyślne") }}</button>
    </div>
  </section>
</template>
