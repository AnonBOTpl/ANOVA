<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import {
  etaLabel,
  formatBytes,
  formatSpeed,
  progressLabel,
  progressWidth,
  stateLabel,
  stateTone,
  taskTitle,
} from "../format";
import type { TaskDto } from "../types";

defineProps<{ tasks: TaskDto[]; total: number; selected: string | null }>();

defineEmits<{ (event: "select", taskId: string): void }>();

/** Widths the user can drag. The name column keeps the remaining space. */
/** Defaults are wide enough for the longest honest label ("Pobieranie metadanych"). */
const COLUMNS = {
  size: 84,
  progress: 130,
  state: 140,
  eta: 88,
  downloaded: 84,
  uploaded: 84,
  downRate: 74,
  upRate: 74,
  peers: 84,
  leech: 64,
} as const;
type ColumnKey = keyof typeof COLUMNS;

const MIN_WIDTH = 64;
const MAX_WIDTH = 320;
const STORAGE_KEY = "anova.task-columns";

const widths = ref<Record<ColumnKey, number>>({ ...COLUMNS });

const gridTemplate = computed(
  () =>
    `22px minmax(0, 1fr) ${widths.value.size}px ${widths.value.progress}px ${widths.value.state}px ${widths.value.eta}px ${widths.value.downloaded}px ${widths.value.uploaded}px ${widths.value.downRate}px ${widths.value.upRate}px ${widths.value.peers}px ${widths.value.leech}px`,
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

onMounted(readStored);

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
      <div></div>
      <div>Nazwa</div>
      <div>
        Rozmiar
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('size', $event)"
        ></span>
      </div>
      <div>
        Postęp
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('progress', $event)"
        ></span>
      </div>
      <div>
        Stan
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('state', $event)"
        ></span>
      </div>
      <div class="num" title="Szacowany czas do końca wybranego podzbioru">
        Pozostało
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('eta', $event)"
        ></span>
      </div>
      <div class="num">
        Pobrane
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('downloaded', $event)"
        ></span>
      </div>
      <div class="num">
        Wysłane
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('uploaded', $event)"
        ></span>
      </div>
      <div class="num" title="Prędkość pobierania">
        Pręd. ↓
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('downRate', $event)"
        ></span>
      </div>
      <div class="num" title="Prędkość wysyłania">
        Pręd. ↑
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('upRate', $event)"
        ></span>
      </div>
      <div class="num" title="Seedy / połączone peery">
        Seed / Peery
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('peers', $event)"
        ></span>
      </div>
      <div class="num" title="Leechowie w swarmie, którzy nie ukończyli pobierania">
        Leech
        <span
          class="grip"
          role="separator"
          aria-orientation="vertical"
          title="Przeciągnij, aby zmienić szerokość kolumny"
          @pointerdown="startDrag('leech', $event)"
        ></span>
      </div>
    </div>
    <div class="body">
      <div
        v-for="task in tasks"
        :key="task.taskId"
        :class="['row', 'task', { selected: task.taskId === selected }]"
        :style="{ gridTemplateColumns: gridTemplate }"
        role="row"
        tabindex="0"
        :aria-selected="task.taskId === selected"
        @click="$emit('select', task.taskId)"
        @keydown.enter="$emit('select', task.taskId)"
        @keydown.space.prevent="$emit('select', task.taskId)"
      >
        <div class="cell">
          <span :class="['dot', stateTone(task.state)]" aria-hidden="true"></span>
        </div>
        <div class="cell name" :title="taskTitle(task)">{{ taskTitle(task) }}</div>
        <div class="cell num">{{ task.totalBytes ? formatBytes(task.totalBytes) : "—" }}</div>
        <div class="cell progress">
          <span class="track" aria-hidden="true"><i :style="{ width: progressWidth(task) }"></i></span>
          <b>{{ progressLabel(task) }}</b>
        </div>
        <div :class="['cell', 'state', stateTone(task.state)]">{{ stateLabel(task.state) }}</div>
        <div class="cell num">{{ etaLabel(task) }}</div>
        <div class="cell num">{{ formatBytes(task.downloadedBytes) }}</div>
        <div class="cell num">{{ formatBytes(task.uploadedBytes) }}</div>
        <div class="cell num">{{ formatSpeed(task.downloadRate) }}</div>
        <div class="cell num">{{ formatSpeed(task.uploadRate) }}</div>
        <div class="cell num">{{ task.seeds }} / {{ task.peers }}</div>
        <div class="cell num">{{ task.leechers }}</div>
      </div>
      <p v-if="tasks.length === 0" class="empty">
        {{ total === 0 ? "Brak zadań. Dodaj magnet albo plik .torrent." : "Brak zadań dla tego filtra." }}
      </p>
    </div>
  </section>
</template>
