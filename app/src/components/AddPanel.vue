<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import {
  buildFileTree,
  defaultSelection,
  folderSelectionState,
  selectedBytes,
  toggleIndices,
  type TreeRow,
} from "../file-tree";
import { describeError, formatBytes, stateLabel } from "../format";
import { invoke } from "../ipc";
import type { AddOutcomeDto, PreviewDto, PreviewStartDto } from "../types";

const props = defineProps<{ mode: "magnet" | "torrent"; downloadDir: string }>();

const emit = defineEmits<{
  (event: "close"): void;
  (event: "added", outcome: AddOutcomeDto): void;
  (event: "alreadyAdded", taskId: string): void;
}>();

const value = ref("");
const input = ref<HTMLInputElement | null>(null);
const fileInput = ref<HTMLInputElement | null>(null);
const pickedName = ref("");
const pickedBytes = ref<number[] | null>(null);
const pickError = ref("");

const phase = ref<"input" | "preview">("input");
const preview = ref<PreviewDto | null>(null);
const selected = ref<number[]>([]);
const paused = ref(false);
const error = ref("");
const busy = ref(false);

let previewId: string | null = null;
let pollTimer: number | undefined;
/** True once the handle is committed or gone: unmount must not cancel it. */
let settled = false;
let unmounted = false;

const files = computed(() => preview.value?.files ?? []);
const tree = computed(() => buildFileTree(files.value));
const chosenBytes = computed(() => selectedBytes(files.value, selected.value));

onMounted(() => input.value?.focus());
onUnmounted(() => {
  unmounted = true;
  stopPolling();
  void cancelPreview();
});

function stopPolling(): void {
  if (pollTimer !== undefined) {
    window.clearInterval(pollTimer);
    pollTimer = undefined;
  }
}

function cancelPreview(): Promise<void> {
  stopPolling();
  const id = previewId;
  previewId = null;
  if (!id || settled) return Promise.resolve();
  settled = true;
  // A preview that is already gone is not an error the user needs to see.
  return invoke("cancel_preview", { previewId: id }).then(
    () => undefined,
    () => undefined,
  );
}

function close(): void {
  if (busy.value) return;
  void cancelPreview();
  emit("close");
}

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

function sourceArgs(): Record<string, unknown> | null {
  const savePath = props.downloadDir || undefined;
  if (props.mode === "torrent") {
    if (!pickedBytes.value || !pickedName.value) return null;
    return { torrentBytes: pickedBytes.value, torrentName: pickedName.value, savePath };
  }
  const trimmed = value.value.trim();
  if (!trimmed) return null;
  return { magnet: trimmed, savePath };
}

async function start(): Promise<void> {
  const args = sourceArgs();
  if (!args || busy.value) return;
  busy.value = true;
  error.value = "";
  try {
    const start = await invoke<PreviewStartDto>("start_preview", args);
    if (start.status === "alreadyAdded") {
      settled = true;
      emit("alreadyAdded", start.taskId);
      return;
    }
    previewId = start.previewId;
    // Esc can close the window while `start_preview` was still in flight:
    // nobody would otherwise cancel the handle that just appeared.
    if (unmounted) {
      await cancelPreview();
      return;
    }
    phase.value = "preview";
    await poll();
    if (previewId && files.value.length === 0) {
      pollTimer = window.setInterval(() => void poll(), 400);
    }
  } catch (caught) {
    error.value = describeError(caught);
  } finally {
    busy.value = false;
  }
}

/** Reads the transient handle until metadata arrives; preview ids never reach
 *  the task list, so there is no event to wait for. */
async function poll(): Promise<void> {
  const id = previewId;
  if (!id) return;
  try {
    const status = await invoke<PreviewDto>("preview_status", { previewId: id });
    if (previewId !== id) return;
    preview.value = status;
    if (status.files.length > 0) {
      stopPolling();
      // D2: every file is wanted until the user deselects something.
      if (selected.value.length === 0) selected.value = defaultSelection(status.files);
    }
  } catch (caught) {
    if (previewId !== id) return;
    stopPolling();
    error.value = describeError(caught);
  }
}

async function add(): Promise<void> {
  if (!previewId || selected.value.length === 0 || busy.value) return;
  const id = previewId;
  busy.value = true;
  error.value = "";
  // Keep the handle safe while the commit runs; a failed commit puts it back.
  settled = true;
  try {
    const outcome = await invoke<AddOutcomeDto>("commit_preview", {
      previewId: id,
      selected: selected.value,
      paused: paused.value,
    });
    settled = true;
    stopPolling();
    emit("added", outcome);
  } catch (caught) {
    settled = false;
    error.value = describeError(caught);
    if (unmounted) {
      await cancelPreview();
      return;
    }
  } finally {
    busy.value = false;
  }
}

function toggleFolder(row: TreeRow): void {
  const checked = folderSelectionState(row, selected.value) !== "all";
  selected.value = toggleIndices(selected.value, row.indices, checked);
}

function toggleFile(index: number, checked: boolean): void {
  selected.value = toggleIndices(selected.value, [index], checked);
}

function selectAll(): void {
  selected.value = defaultSelection(files.value);
}
</script>

<template>
  <div class="overlay" @click.self="close">
    <div
      class="dialog add"
      role="dialog"
      aria-modal="true"
      :aria-label="phase === 'preview' ? 'Wybierz pliki do pobrania' : mode === 'magnet' ? 'Dodaj magnet' : 'Dodaj plik .torrent'"
      @keydown.esc="close"
    >
      <h2>
        {{ phase === "preview" ? "Wybierz pliki do pobrania" : mode === "magnet" ? "Dodaj magnet" : "Dodaj plik .torrent" }}
      </h2>

      <form v-if="phase === 'input'" @submit.prevent="start">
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
        <p v-if="error" class="pick-error">{{ error }}</p>
        <div class="dialog-actions">
          <button type="button" @click="close">Anuluj</button>
          <button type="submit" :disabled="busy || !sourceArgs()">
            {{ busy ? "Pobieranie metadanych…" : "Dalej" }}
          </button>
        </div>
      </form>

      <div v-else class="form">
        <p class="preview-status">
          {{ files.length > 0 ? `Metadane gotowe · ${stateLabel(preview?.state)}` : "Pobieranie metadanych…" }}
          <span v-if="files.length === 0" class="hint">({{ stateLabel(preview?.state) }})</span>
        </p>

        <template v-if="tree.length > 0">
          <div class="file-tree" role="tree" aria-label="Pliki torrenta">
            <div
              v-for="row in tree"
              :key="row.key"
              class="tree-row"
              role="treeitem"
              :aria-level="row.depth + 1"
              :style="{ paddingLeft: `${8 + row.depth * 14}px` }"
            >
              <input
                type="checkbox"
                :checked="row.folder ? folderSelectionState(row, selected) === 'all' : selected.includes(row.indices[0])"
                :indeterminate.prop="row.folder && folderSelectionState(row, selected) === 'partial'"
                :aria-label="row.name"
                @change="
                  row.folder
                    ? toggleFolder(row)
                    : toggleFile(row.indices[0], ($event.target as HTMLInputElement).checked)
                "
              />
              <span class="tree-name" :title="row.name">
                {{ row.name }}<span v-if="row.folder" class="tree-count"> · {{ row.indices.length }}</span>
              </span>
              <span class="num">{{ formatBytes(row.size) }}</span>
            </div>
          </div>

          <div class="tree-actions">
            <button type="button" @click="selectAll">Zaznacz wszystko</button>
            <button type="button" @click="selected = []">Odznacz wszystko</button>
            <span class="spacer"></span>
            <span class="hint">wybrane {{ selected.length }} z {{ files.length }} · {{ formatBytes(chosenBytes) }}</span>
          </div>

          <label class="check">
            <input v-model="paused" type="checkbox" />
            Dodaj wstrzymane
          </label>
          <p class="hint">Katalog pobierania: {{ preview?.savePath || downloadDir || "—" }}</p>
          <p v-if="error" class="pick-error">{{ error }}</p>
          <div class="dialog-actions">
            <button type="button" :disabled="busy" @click="close">Anuluj</button>
            <button type="button" :disabled="busy || selected.length === 0" @click="add">
              {{ busy ? "Dodawanie…" : "Dodaj do pobrania" }}
            </button>
          </div>
        </template>

        <template v-else>
          <p v-if="error" class="pick-error">{{ error }}</p>
          <div class="dialog-actions">
            <button type="button" @click="close">Anuluj</button>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>
