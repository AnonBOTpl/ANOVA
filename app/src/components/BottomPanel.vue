<script setup lang="ts">
import { computed, ref, watch } from "vue";
import FileSelectionTree from "./FileSelectionTree.vue";
import { etaLabel, formatBytes, formatSpeed, progressLabel, stateLabel, taskTitle } from "../format";
import type { LimitsDto, LogEntry, TaskDto } from "../types";

const props = defineProps<{
  task: TaskDto | null;
  events: LogEntry[];
}>();

const emit = defineEmits<{
  (event: "selection", selected: number[]): void;
  (event: "limits", limits: LimitsDto): void;
  (event: "edit-trackers"): void;
}>();

const tab = ref<"files" | "summary" | "trackers" | "activity">("files");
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

watch(
  () => props.task?.limits,
  (limits) => {
    limitDown.value = String(Math.round((limits?.downloadBps ?? 0) / 1024));
    limitUp.value = String(Math.round((limits?.uploadBps ?? 0) / 1024));
  },
  { immediate: true, deep: true },
);

const editable = computed(() => (props.task?.files.length ?? 0) > 0);

function commit(next: number[]): void {
  if (!editable.value) return;
  draft.value = next;
  emit("selection", next);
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
    <div v-if="task" class="detail-head">
      <b>{{ taskTitle(task) }}</b>
      <span>{{ stateLabel(task.state) }} · {{ formatBytes(task.totalBytes) }}</span>
    </div>

    <div class="tabs" role="tablist">
      <button type="button" role="tab" :aria-selected="tab === 'files'" @click="tab = 'files'">
        Pliki
      </button>
      <button type="button" role="tab" :aria-selected="tab === 'summary'" @click="tab = 'summary'">
        Podsumowanie
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'trackers'"
        @click="tab = 'trackers'"
      >
        Trackery
        <span class="count">{{ task?.trackers.length ?? 0 }}</span>
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'activity'"
        @click="tab = 'activity'"
      >
        Aktywność <span class="count">{{ events.length }}</span>
      </button>
    </div>

    <div v-if="tab === 'files'" class="panel-scroll">
      <p v-if="!task" class="empty">Wybierz zadanie w tabeli.</p>
      <p v-else-if="task.files.length === 0" class="empty">
        Metadane jeszcze nie dotarły ({{ stateLabel(task.state) }}). Lista plików pojawi się po ich
        odebraniu; do tego czasu nic nie jest pobierane.
      </p>
      <FileSelectionTree
        v-else
        :key="task.taskId"
        class="files-tree"
        :files="task.files"
        :selected="draft"
        default-collapsed
        @update:selected="commit"
      />
    </div>

    <div v-else-if="tab === 'summary'" class="panel-scroll">
      <p v-if="!task" class="empty">Wybierz zadanie w tabeli.</p>
      <div v-else class="summary-grid">
        <div class="summary-item"><span>Stan</span><b>{{ stateLabel(task.state) }}</b></div>
        <div class="summary-item"><span>Postęp</span><b>{{ progressLabel(task) }}</b></div>
        <div class="summary-item"><span>Rozmiar</span><b>{{ formatBytes(task.totalBytes) }}</b></div>
        <div class="summary-item">
          <span>Pozostało</span><b>{{ etaLabel(task) }}</b>
        </div>
        <div class="summary-item">
          <span>Pobrano</span><b>{{ formatBytes(task.downloadedBytes) }}</b>
        </div>
        <div class="summary-item">
          <span>Wysłano</span><b>{{ formatBytes(task.uploadedBytes) }}</b>
        </div>
        <div class="summary-item">
          <span>Prędkości</span
          ><b>↓ {{ formatSpeed(task.downloadRate) }} · ↑ {{ formatSpeed(task.uploadRate) }}</b>
        </div>
        <div class="summary-item">
          <span>Seedy / peery</span><b>{{ task.seeds }} / {{ task.peers }}</b>
        </div>
        <div class="summary-item wide">
          <span>Katalog</span><b :title="task.savePath">{{ task.savePath }}</b>
        </div>
      </div>
    </div>

    <div v-else-if="tab === 'trackers'" class="panel-scroll">
      <p v-if="!task" class="empty">Wybierz zadanie w tabeli.</p>
      <div v-else class="tracker-pane">
        <div class="tracker-head">
          <span class="hint">{{ task.trackers.length }} trackerów dla tego zadania</span>
          <button type="button" @click="emit('edit-trackers')">Edytuj trackery…</button>
        </div>
        <p v-if="task.trackers.length === 0" class="empty">
          Brak trackerów. To zadanie korzysta tylko z DHT, PEX lub peerów przekazanych przez
          magnet.
        </p>
        <ul v-else class="tracker-detail-list">
          <li v-for="tracker in task.trackers" :key="tracker.url">
            <span class="tracker-url" :title="tracker.url">{{ tracker.url }}</span>
            <span class="hint">tier {{ tracker.tier }}</span>
          </li>
        </ul>
      </div>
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
  </section>
</template>
