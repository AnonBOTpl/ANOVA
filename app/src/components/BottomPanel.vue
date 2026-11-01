<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { formatBytes, stateLabel } from "../format";
import type { LogEntry, TaskDto } from "../types";

const props = defineProps<{
  task: TaskDto | null;
  events: LogEntry[];
}>();

const emit = defineEmits<{ (event: "selection", selected: number[]): void }>();

const tab = ref<"files" | "events">("files");
const draft = ref<number[]>([]);

watch(
  () => props.task?.files,
  (files) => {
    draft.value = (files ?? []).filter((file) => file.selected).map((file) => file.index);
  },
  { immediate: true, deep: true },
);

const committed = computed(
  () => new Set((props.task?.files ?? []).filter((file) => file.selected).map((file) => file.index)),
);

/** True when the boxes differ from what the engine has accepted. */
const dirty = computed(() => {
  if (draft.value.length !== committed.value.size) return true;
  return draft.value.some((index) => !committed.value.has(index));
});

function toggle(index: number, checked: boolean): void {
  draft.value = checked
    ? [...draft.value, index].sort((left, right) => left - right)
    : draft.value.filter((value) => value !== index);
}

function selectAll(): void {
  draft.value = (props.task?.files ?? []).map((file) => file.index);
}

function selectNone(): void {
  draft.value = [];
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

    <div v-if="tab === 'files' && task && task.files.length > 0" class="panel-foot">
      <button type="button" @click="selectAll">Zaznacz wszystko</button>
      <button type="button" @click="selectNone">Odznacz wszystko</button>
      <span class="spacer"></span>
      <span class="hint">Wybrane {{ draft.length }} z {{ task.files.length }}</span>
      <button type="button" :disabled="!dirty" @click="emit('selection', draft)">
        Zastosuj wybór
      </button>
    </div>
  </section>
</template>
