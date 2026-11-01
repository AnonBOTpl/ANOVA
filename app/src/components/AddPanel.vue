<script setup lang="ts">
import { onMounted, ref } from "vue";

const props = defineProps<{ mode: "magnet" | "torrent"; downloadDir: string }>();

const emit = defineEmits<{
  (event: "close"): void;
  (event: "submit", payload: { mode: "magnet" | "torrent"; value: string }): void;
}>();

const value = ref("");
const input = ref<HTMLInputElement | null>(null);

onMounted(() => input.value?.focus());

function submit(): void {
  const trimmed = value.value.trim();
  if (!trimmed) return;
  emit("submit", { mode: props.mode, value: trimmed });
}
</script>

<template>
  <div class="overlay" @click.self="emit('close')">
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      :aria-label="mode === 'magnet' ? 'Dodaj magnet' : 'Dodaj plik .torrent'"
      @keydown.esc="emit('close')"
    >
      <h2>{{ mode === "magnet" ? "Dodaj magnet" : "Dodaj plik .torrent" }}</h2>
      <form @submit.prevent="submit">
        <label for="add-value">
          {{ mode === "magnet" ? "Adres magnet" : "Ścieżka do pliku .torrent" }}
        </label>
        <input
          id="add-value"
          ref="input"
          v-model="value"
          :placeholder="mode === 'magnet' ? 'magnet:?xt=urn:btih:…' : 'C:\\…\\plik.torrent'"
          autocomplete="off"
        />
        <p class="hint">Katalog pobierania: {{ downloadDir || "—" }}</p>
        <div class="dialog-actions">
          <button type="button" @click="emit('close')">Anuluj</button>
          <button type="submit" :disabled="!value.trim()">Dodaj</button>
        </div>
      </form>
    </div>
  </div>
</template>
