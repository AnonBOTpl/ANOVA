<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { formatBytes, stateLabel } from "../format";
import type { LimitsDto, LogEntry, TaskDto } from "../types";

const props = defineProps<{
  task: TaskDto | null;
  events: LogEntry[];
}>();

const emit = defineEmits<{
  (event: "selection", selected: number[]): void;
  (event: "limits", limits: LimitsDto): void;
}>();

const tab = ref<"files" | "events">("files");
const draft = ref<number[]>([]);
const limitDown = ref("0");
const limitUp = ref("0");

watch(
  () => props.task?.files,
  (files) => {
    draft.value = (files ?? []).filter((file) => file.selected).map((file) => file.index);
  },
  { immediate: true, deep: true },
);

// The inputs follow the selected task, so switching rows never shows the
// previous task's caps as if they belonged to the new one.
watch(
  () => props.task?.limits,
  (limits) => {
    limitDown.value = String(Math.round((limits?.downloadBps ?? 0) / 1024));
    limitUp.value = String(Math.round((limits?.uploadBps ?? 0) / 1024));
  },
  { immediate: true, deep: true },
);

/**
 * The add dialog chooses the files before the task exists (D2), but the user
 * may change their mind later: a tick here calls `set_selection` on the
 * running task, so newly selected files start and deselected ones stop (the
 * user's decision of 9.11.2026 supersedes the D3 read-only rule).
 */
const editable = computed(() => (props.task?.files.length ?? 0) > 0);

/**
 * A tick is the decision: there is no "apply" step, so the engine is told at
 * once and the row switches from "Wybierz pliki" to downloading immediately.
 */
function commit(next: number[]): void {
  if (!editable.value) return;
  draft.value = next;
  emit("selection", next);
}

function toggle(index: number, checked: boolean): void {
  commit(
    checked
      ? [...draft.value, index].sort((left, right) => left - right)
      : draft.value.filter((value) => value !== index),
  );
}

function selectAll(): void {
  commit((props.task?.files ?? []).map((file) => file.index));
}

function selectNone(): void {
  commit([]);
}

function applyLimits(): void {
  emit("limits", {
    downloadBps: Math.max(0, Math.round(Number(limitDown.value) * 1024)) || 0,
    uploadBps: Math.max(0, Math.round(Number(limitUp.value) * 1024)) || 0,
  });
}
</script>

<template>
  <section class="bottom">
    <div class="tabs" role="tablist">
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'files'"
        @click="tab = 'files'"
      >
        Pliki
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'events'"
        @click="tab = 'events'"
      >
        Zdarzenia <span class="count">{{ events.length }}</span>
      </button>
    </div>

    <div v-if="tab === 'files'" class="panel-scroll">
      <p v-if="!task" class="empty">Wybierz zadanie w tabeli.</p>
      <p v-else-if="task.files.length === 0" class="empty">
        Metadane jeszcze nie dotarły ({{ stateLabel(task.state) }}). Lista plików pojawi się po ich
        odebraniu; do tego czasu nic nie jest pobierane.
      </p>
      <table v-else class="files">
        <thead>
          <tr>
            <th></th>
            <th>Ścieżka</th>
            <th>Rozmiar</th>
            <th>Priorytet</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="file in task.files" :key="file.index">
            <td>
              <input
                type="checkbox"
                :checked="draft.includes(file.index)"
                :disabled="!editable"
                :aria-label="file.path"
                @change="toggle(file.index, ($event.target as HTMLInputElement).checked)"
              />
            </td>
            <td class="path" :title="file.path">{{ file.path }}</td>
            <td class="num">{{ formatBytes(file.size) }}</td>
            <td>{{ draft.includes(file.index) ? "normalny" : "pominięty" }}</td>
          </tr>
        </tbody>
      </table>
    </div>

    <div v-else class="panel-scroll log">
      <p v-if="events.length === 0" class="empty">Brak zdarzeń.</p>
      <div v-for="entry in events" :key="entry.id" :class="['line', { bad: entry.bad }]">
        <span class="seq">#{{ entry.id }}</span>{{ entry.text }}
      </div>
    </div>

    <div v-if="task" class="task-limits">
      <span class="label">Limity zadania</span>
      <label>
        ↓
        <input
          v-model="limitDown"
          type="number"
          min="0"
          step="16"
          aria-label="Limit pobierania zadania w KiB/s"
        />
        KiB/s
      </label>
      <label>
        ↑
        <input
          v-model="limitUp"
          type="number"
          min="0"
          step="16"
          aria-label="Limit wysyłania zadania w KiB/s"
        />
        KiB/s
      </label>
      <button type="button" @click="applyLimits">Zastosuj</button>
      <span class="hint">0 = tylko limit sesji</span>
    </div>

    <div v-if="tab === 'files' && task && task.files.length > 0" class="panel-foot">
      <template v-if="editable">
        <button type="button" @click="selectAll">Zaznacz wszystko</button>
        <button type="button" @click="selectNone">Odznacz wszystko</button>
      </template>
      <span class="spacer"></span>
      <span class="hint">
        Zaznaczenie działa od razu · wybrane {{ draft.length }} z {{ task.files.length }}
      </span>
    </div>
  </section>
</template>
