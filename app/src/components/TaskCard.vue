<script setup lang="ts">
import { computed, ref, watch } from "vue";
import type { TaskDto } from "../types";
import { formatBytes, isErrorState, progressText, stateLabel } from "../format";

const props = defineProps<{ task: TaskDto }>();

const emit = defineEmits<{
  (event: "action", action: string, selected?: number[]): void;
}>();

const selected = ref<number[]>([]);

watch(
  () => props.task.files,
  (files) => {
    selected.value = files.filter((file) => file.selected).map((file) => file.index);
  },
  { immediate: true },
);

const title = computed(() => props.task.files[0]?.path ?? props.task.taskId.slice(0, 16));
const progress = computed(() => progressText(props.task.progress));

function toggle(index: number, checked: boolean): void {
  selected.value = checked
    ? [...selected.value, index]
    : selected.value.filter((value) => value !== index);
}
</script>

<template>
  <article class="task" :data-task="task.taskId">
    <div class="task-head">
      <div>
        <strong :title="title">{{ title }}</strong>
        <span class="muted mono">{{ task.taskId.slice(0, 12) }}</span>
      </div>
      <span :class="['badge', { bad: isErrorState(task.state) }]">{{ stateLabel(task.state) }}</span>
    </div>

    <p class="muted stats">
      postęp {{ progress }} · wybrane {{ formatBytes(task.wantedDoneBytes) }} /
      {{ formatBytes(task.wantedBytes) }} · torrent {{ formatBytes(task.totalBytes) }} · pobrano
      {{ formatBytes(task.downloadedBytes) }} · wysłano {{ formatBytes(task.uploadedBytes) }}
    </p>

    <ul v-if="task.files.length > 0" class="files">
      <li v-for="file in task.files" :key="file.index">
        <label>
          <input
            type="checkbox"
            :checked="selected.includes(file.index)"
            @change="toggle(file.index, ($event.target as HTMLInputElement).checked)"
          />
          <span>{{ file.path }} ({{ formatBytes(file.size) }})</span>
        </label>
      </li>
    </ul>

    <div v-if="task.files.length > 0" class="task-actions">
      <button type="button" @click="emit('action', 'apply-selection', selected)">
        Zastosuj wybór plików
      </button>
    </div>

    <div class="task-actions">
      <button v-if="task.paused" type="button" @click="emit('action', 'resume')">Wznów</button>
      <button v-else type="button" @click="emit('action', 'pause')">Wstrzymaj</button>
      <button type="button" @click="emit('action', 'cancel_add')">Anuluj dodawanie</button>
      <button type="button" @click="emit('action', 'remove')">Usuń zadanie</button>
      <button type="button" class="danger" @click="emit('action', 'remove-data')">
        Usuń z danymi
      </button>
    </div>
  </article>
</template>
