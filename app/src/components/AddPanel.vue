<script setup lang="ts">
import { onMounted, ref } from "vue";

const props = defineProps<{ mode: "magnet" | "torrent"; downloadDir: string }>();

const emit = defineEmits<{
  (event: "close"): void;
  (
    event: "submit",
    payload: { mode: "magnet" | "torrent"; value: string; bytes?: number[]; name?: string },
  ): void;
}>();

const value = ref("");
const input = ref<HTMLInputElement | null>(null);
const fileInput = ref<HTMLInputElement | null>(null);
const pickedName = ref("");
const pickedBytes = ref<number[] | null>(null);
const pickError = ref("");

onMounted(() => input.value?.focus());

/** WebView2 opens the Windows file dialog for a file input; the bytes are all
 *  the engine needs, so no plugin and no absolute path are involved. */
async function pick(event: Event): Promise<void> {
  const file = (event.target as HTMLInputElement).files?.[0];
  if (!file) return;
  pickError.value = "";
  try {
    const bytes = new Uint8Array(await file.arrayBuffer());
    if (bytes.length === 0) {
      pickError.value = "Ten plik jest pusty.";
      return;
    }
    pickedBytes.value = Array.from(bytes);
    pickedName.value = file.name;
  } catch (error) {
    pickError.value = `Nie udało się odczytać pliku: ${String(error)}`;
  }
}

function clearPick(): void {
  pickedBytes.value = null;
  pickedName.value = "";
  pickError.value = "";
  if (fileInput.value) fileInput.value.value = "";
}

function submit(): void {
  if (props.mode === "torrent") {
    if (!pickedBytes.value || !pickedName.value) return;
    emit("submit", {
      mode: "torrent",
      value: "",
      bytes: pickedBytes.value,
      name: pickedName.value,
    });
    return;
  }
  const trimmed = value.value.trim();
  if (!trimmed) return;
  emit("submit", { mode: "magnet", value: trimmed });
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
        <template v-if="mode === 'magnet'">
          <label for="add-value">Adres magnet</label>
          <input
            id="add-value"
            ref="input"
            v-model="value"
            placeholder="magnet:?xt=urn:btih:…"
            autocomplete="off"
          />
        </template>

        <template v-else>
          <input
            ref="fileInput"
            type="file"
            accept=".torrent,application/x-bittorrent"
            class="file-input"
            @change="pick"
          />
          <div class="file-row">
            <button type="button" @click="fileInput?.click()">Wybierz plik .torrent…</button>
            <span class="file-name" :title="pickedName">{{ pickedName || "Nie wybrano pliku" }}</span>
            <button v-if="pickedName" type="button" @click="clearPick">Wyczyść</button>
          </div>
          <p v-if="pickError" class="pick-error">{{ pickError }}</p>
        </template>

        <p class="hint">Katalog pobierania: {{ downloadDir || "—" }}</p>
        <div class="dialog-actions">
          <button type="button" @click="emit('close')">Anuluj</button>
          <button type="submit" :disabled="mode === 'torrent' ? !pickedBytes : !value.trim()">
            Dodaj
          </button>
        </div>
      </form>
    </div>
  </div>
</template>
