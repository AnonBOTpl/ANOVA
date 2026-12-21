<script setup lang="ts">
import { computed, ref } from "vue";
import {
  etaLabel,
  formatBytes,
  formatSpeed,
  progressLabel,
  progressWidth,
  stateLabel,
  stateTone,
  taskMeta,
  taskTitle,
} from "../format";
import { sortTasks, type SortDirection, type TaskSortKey } from "../task-filter";
import type { TaskDto } from "../types";

const props = defineProps<{ tasks: TaskDto[]; total: number; selected: string | null }>();

const emit = defineEmits<{
  (event: "select", taskId: string): void;
  (event: "menu", taskId: string, x: number, y: number): void;
}>();

/** Widths the user can drag. The name column keeps the remaining space. */
/** Defaults are wide enough for the longest honest label ("Pobieranie metadanych"). */
const COLUMNS = {
  size: 92,
  progress: 76,
  state: 132,
  eta: 88,
  downloaded: 84,
  uploaded: 84,
  downRate: 74,
  upRate: 74,
  peers: 84,
  leech: 64,
} as const;
type ColumnKey = keyof typeof COLUMNS;

interface Header {
  key: TaskSortKey;
  label: string;
  width?: ColumnKey;
  numeric?: boolean;
  title?: string;
}

/** One entry per grid column, in the same order as the row cells. */
const HEADERS: Header[] = [
  { key: "name", label: "Nazwa" },
  { key: "size", label: "Rozmiar", width: "size", numeric: true },
  { key: "progress", label: "Postęp", width: "progress", numeric: true },
  { key: "state", label: "Stan", width: "state" },
  {
    key: "eta",
    label: "Pozostało",
    width: "eta",
    numeric: true,
    title: "Szacowany czas do końca wybranego podzbioru; kliknięcie sortuje po pozostałych bajtach",
  },
  { key: "downloaded", label: "Pobrane", width: "downloaded", numeric: true },
  { key: "uploaded", label: "Wysłane", width: "uploaded", numeric: true },
  {
    key: "downRate",
    label: "Pręd. ↓",
    width: "downRate",
    numeric: true,
    title: "Prędkość pobierania",
  },
  {
    key: "upRate",
    label: "Pręd. ↑",
    width: "upRate",
    numeric: true,
    title: "Prędkość wysyłania",
  },
  {
    key: "peers",
    label: "Seed / Peery",
    width: "peers",
    numeric: true,
    title: "Seedy / połączone peery",
  },
  {
    key: "leech",
    label: "Leech",
    width: "leech",
    numeric: true,
    title: "Leechowie w swarmie, którzy nie ukończyli pobierania",
  },
];

const MIN_WIDTH = 64;
const MAX_WIDTH = 320;
// v2: the progress bar moved under the name, so old stored widths no longer fit.
const STORAGE_KEY = "anova.task-columns-v2";

const widths = ref<Record<ColumnKey, number>>({ ...COLUMNS });
const sortKey = ref<TaskSortKey | null>(null);
const sortDirection = ref<SortDirection>("asc");

const gridTemplate = computed(
  () =>
    `minmax(0, 1fr) ${widths.value.size}px ${widths.value.progress}px ${widths.value.state}px ${widths.value.eta}px ${widths.value.downloaded}px ${widths.value.uploaded}px ${widths.value.downRate}px ${widths.value.upRate}px ${widths.value.peers}px ${widths.value.leech}px`,
);

const sortedTasks = computed(() =>
  sortKey.value ? sortTasks(props.tasks, sortKey.value, sortDirection.value) : props.tasks,
);

function clamp(value: number): number {
  return Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, Math.round(value)));
}

function readStored(): void {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as Partial<Record<ColumnKey, number>>;
    for (const key of Object.keys(COLUMNS) as ColumnKey[]) {
      const value = parsed[key];
      if (typeof value === "number" && Number.isFinite(value)) widths.value[key] = clamp(value);
    }
  } catch {
    // A broken cache falls back to the defaults; not worth a message.
  }
}

function store(): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(widths.value));
  } catch {
    // The widths still hold for this session.
  }
}

readStored();

function toggleSort(key: TaskSortKey): void {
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

function startHeaderDrag(header: Header, event: PointerEvent): void {
  if (header.width) startDrag(header.width, event);
}

function startDrag(key: ColumnKey, event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  const handle = event.currentTarget as HTMLElement;
  const startX = event.clientX;
  const startWidth = widths.value[key];
  handle.setPointerCapture(event.pointerId);
  document.body.classList.add("column-resize");

  const move = (moveEvent: PointerEvent): void => {
    widths.value[key] = clamp(startWidth + moveEvent.clientX - startX);
  };
  const finish = (): void => {
    handle.removeEventListener("pointermove", move);
    handle.removeEventListener("pointerup", finish);
    handle.removeEventListener("pointercancel", finish);
    document.body.classList.remove("column-resize");
    store();
  };

  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", finish);
  handle.addEventListener("pointercancel", finish);
}
</script>

<template>
  <section class="tasks" aria-label="Zadania">
    <div class="row head" role="row" :style="{ gridTemplateColumns: gridTemplate }">
      <div
        v-for="header in HEADERS"
        :key="header.key"
        :class="['sortable', { num: header.numeric }]"
        role="columnheader"
        :aria-sort="ariaSort(header.key)"
        :title="header.title ?? `Sortuj według: ${header.label}`"
        @click="toggleSort(header.key)"
      >
        {{ header.label }}<span
          v-if="sortKey === header.key"
          class="sort-arrow"
          aria-hidden="true"
        >{{ sortDirection === "asc" ? "▲" : "▼" }}</span>
        <span
          v-if="header.width"
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown.stop="startHeaderDrag(header, $event)"
          @click.stop
        ></span>
      </div>
    </div>
    <div class="body">
      <div
        v-for="task in sortedTasks"
        :key="task.taskId"
        :class="['row', 'task', { selected: task.taskId === selected }]"
        :style="{ gridTemplateColumns: gridTemplate }"
        role="row"
        tabindex="0"
        :aria-selected="task.taskId === selected"
        @click="$emit('select', task.taskId)"
        @keydown.enter="$emit('select', task.taskId)"
        @keydown.space.prevent="$emit('select', task.taskId)"
        @contextmenu.prevent="emit('menu', task.taskId, $event.clientX, $event.clientY)"
      >
        <div class="cell name" :title="`${taskTitle(task)}\n${task.savePath}`">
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
            :aria-label="`Postęp: ${progressLabel(task)}`"
          ><i :style="{ width: progressWidth(task) }"></i></span>
        </div>
        <div class="cell num size">
          <span>{{ task.totalBytes ? formatBytes(task.totalBytes) : "—" }}</span>
          <small v-if="task.wantedBytes && task.wantedBytes !== task.totalBytes">
            wybrane {{ formatBytes(task.wantedBytes) }}
          </small>
        </div>
        <div class="cell num progress-value">{{ progressLabel(task) }}</div>
        <div class="cell state">
          <span :class="['badge', stateTone(task.state)]"><i></i>{{ stateLabel(task.state) }}</span>
        </div>
        <div class="cell num">{{ etaLabel(task) }}</div>
        <div class="cell num">{{ formatBytes(task.downloadedBytes) }}</div>
        <div class="cell num">{{ formatBytes(task.uploadedBytes) }}</div>
        <div :class="['cell', 'num', 'rate-down', { active: task.downloadRate > 0 }]">
          {{ formatSpeed(task.downloadRate) }}
        </div>
        <div :class="['cell', 'num', 'rate-up', { active: task.uploadRate > 0 }]">
          {{ formatSpeed(task.uploadRate) }}
        </div>
        <div class="cell num">{{ task.seeds }} / {{ task.peers }}</div>
        <div class="cell num">{{ task.leechers }}</div>
      </div>
      <p v-if="tasks.length === 0" class="empty">
        {{ total === 0 ? "Brak zadań. Dodaj magnet albo plik .torrent." : "Brak zadań dla tego filtra." }}
      </p>
    </div>
  </section>
</template>
