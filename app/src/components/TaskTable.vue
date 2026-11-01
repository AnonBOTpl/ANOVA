<script setup lang="ts">
import { formatBytes, progressLabel, progressWidth, stateLabel, stateTone, taskTitle } from "../format";
import type { TaskDto } from "../types";

defineProps<{ tasks: TaskDto[]; selected: string | null }>();

defineEmits<{ (event: "select", taskId: string): void }>();
</script>

<template>
  <section class="tasks" aria-label="Zadania">
    <div class="row head" role="row">
      <div></div>
      <div>Nazwa</div>
      <div>Rozmiar</div>
      <div>Postęp</div>
      <div>Stan</div>
      <div class="num">Pobrane</div>
      <div class="num">Wysłane</div>
    </div>
    <div class="body">
      <div
        v-for="task in tasks"
        :key="task.taskId"
        :class="['row', 'task', { selected: task.taskId === selected }]"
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
        <div class="cell num">{{ formatBytes(task.totalBytes) }}</div>
        <div class="cell progress">
          <span class="track" aria-hidden="true"><i :style="{ width: progressWidth(task) }"></i></span>
          <b>{{ progressLabel(task) }}</b>
        </div>
        <div :class="['cell', 'state', stateTone(task.state)]">{{ stateLabel(task.state) }}</div>
        <div class="cell num">{{ formatBytes(task.downloadedBytes) }}</div>
        <div class="cell num">{{ formatBytes(task.uploadedBytes) }}</div>
      </div>
      <p v-if="tasks.length === 0" class="empty">
        Brak zadań. Dodaj magnet albo plik .torrent.
      </p>
    </div>
  </section>
</template>
