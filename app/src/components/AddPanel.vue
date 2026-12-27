<script setup lang="ts">
import { t } from "../i18n";
import { computed, onMounted, onUnmounted, ref } from "vue";
import DialogFrame from "./DialogFrame.vue";
import TrackerEditor from "./TrackerEditor.vue";
import FileSelectionTree from "./FileSelectionTree.vue";
import { defaultSelection, selectedBytes } from "../file-tree";
import { describeError, formatBytes, stateLabel } from "../format";
import { invoke } from "../ipc";
import { kibInputToBps } from "../task-filter";
import type {
  AddOutcomeDto,
  AdvancedOptionsDto,
  CommitPreviewDto,
  LimitsDto,
  PreviewDto,
  PreviewStartDto,
  TrackerDto,
} from "../types";

const props = defineProps<{
  mode: "magnet" | "torrent";
  downloadDir: string;
  categories: { name: string; dir: string }[];
  initialFile?: { name: string; bytes: number[] } | null;
}>();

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
/** Destination override; empty keeps the preview's download folder. */
const destination = ref("");
const category = ref("");
function onCategoryChange(): void {
  const entry = props.categories.find((item) => item.name === category.value);
  if (entry?.dir) destination.value = entry.dir;
}
const selected = ref<number[]>([]);
const paused = ref(false);
const advanced = ref<AdvancedOptionsDto>({
  superSeeding: false,
  sequential: false,
  disablePex: false,
  disableDht: false,
});
const limitDown = ref("0");
const limitUp = ref("0");
const trackers = ref<TrackerDto[]>([]);
const trackersReady = ref(false);
const trackerEditorOpen = ref(false);
const openSection = ref<"advanced" | "trackers" | "limits" | null>(null);
const error = ref("");
const busy = ref(false);

let treeReady = false;

let previewId: string | null = null;
let pollTimer: number | undefined;
/** True once the handle is committed or gone: unmount must not cancel it. */
let settled = false;
let unmounted = false;

const files = computed(() => preview.value?.files ?? []);
const metadataReady = computed(() => files.value.length > 0);
const chosenBytes = computed(() => selectedBytes(files.value, selected.value));
const advancedSummary = computed(() => {
  const count = [advanced.value.superSeeding, advanced.value.disablePex, advanced.value.disableDht].filter(Boolean).length;
  return count === 0 ? t("domyślne") : `${count} ${count === 1 ? t("opcja włączona") : t("opcje włączone")}`;
});
const trackersSummary = computed(() =>
  trackers.value.length === 0 ? t("brak w źródle") : `${trackers.value.length} ${trackers.value.length === 1 ? "tracker" : t("trackerów")}`,
);
const limitsSummary = computed(() => {
  const down = Number(limitDown.value) || 0;
  const up = Number(limitUp.value) || 0;
  if (down === 0 && up === 0) return t("bez limitów zadania");
  return `↓ ${down === 0 ? "∞" : down} · ↑ ${up === 0 ? "∞" : up} KiB/s`;
});
function toggleSection(section: "advanced" | "trackers" | "limits"): void {
  openSection.value = openSection.value === section ? null : section;
}
const dialogTitle = computed(() =>
  phase.value === "preview"
    ? t("Wybierz pliki do pobrania")
    : props.mode === "magnet"
      ? t("Dodaj magnet")
      : t("Dodaj plik .torrent"),
);

onMounted(() => {
  if (props.initialFile) {
    pickedName.value = props.initialFile.name;
    pickedBytes.value = props.initialFile.bytes;
    void start();
    return;
  }
  input.value?.focus();
});
onUnmounted(() => {
  unmounted = true;
  document.body.classList.remove("marquee-select");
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

/** A fresh attempt starts with the tree collapsed and nothing highlighted. */
function resetPreviewState(): void {
  preview.value = null;
  selected.value = [];
  advanced.value = { superSeeding: false, sequential: false, disablePex: false, disableDht: false };
  limitDown.value = "0";
  limitUp.value = "0";
  trackers.value = [];
  trackersReady.value = false;
  treeReady = false;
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
      pickError.value = t("Ten plik jest pusty.");
      return;
    }
    pickedBytes.value = Array.from(bytes);
    pickedName.value = file.name;
    // The .torrent already carries its metadata, so choosing it opens the file
    // picker directly instead of asking the user to confirm the same file again.
    if (props.mode === "torrent") await start();
  } catch (caught) {
    pickError.value = `${t("Nie udało się odczytać pliku")}: ${String(caught)}`;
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
  resetPreviewState();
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
    if (!trackersReady.value) {
      trackers.value = status.trackers;
      trackersReady.value = true;
    }
    if (status.files.length > 0) {
      stopPolling();
      if (!treeReady) {
        // D2: every file is wanted until the user deselects something.
        selected.value = defaultSelection(status.files);
        treeReady = true;
      }
    }
  } catch (caught) {
    if (previewId !== id) return;
    stopPolling();
    error.value = describeError(caught);
  }
}

async function browseDestination(): Promise<void> {
  const picked = await invoke<string | null>("pick_directory", {
    start: destination.value || preview.value?.savePath || props.downloadDir || null,
  }).catch(() => null);
  if (picked) destination.value = picked;
}

async function add(now = false): Promise<void> {
  if (!previewId || busy.value) return;
  if (!now && selected.value.length === 0) return;
  const id = previewId;
  busy.value = true;
  error.value = "";
  // Keep the handle safe while the commit runs; a failed commit puts it back.
  settled = true;
  try {
    const limits: LimitsDto = {
      downloadBps: kibInputToBps(limitDown.value),
      uploadBps: kibInputToBps(limitUp.value),
    };
    const request: CommitPreviewDto = {
      previewId: id,
      savePath: destination.value.trim() || undefined,
      selected: selected.value,
      paused: paused.value,
      advanced: advanced.value,
      trackers: trackers.value,
      limits,
    };
    const outcome = await invoke<AddOutcomeDto>("commit_preview", { request });
    if (category.value) {
      await invoke("set_category", { taskId: outcome.taskId, category: category.value }).catch(() => {});
    }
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

function saveTrackers(next: TrackerDto[]): void {
  trackers.value = next;
  trackerEditorOpen.value = false;
  // Trackers pasted before metadata arrives help fetch it.
  if (previewId && !metadataReady.value) {
    void invoke("set_preview_trackers", { previewId, trackers: next }).catch(() => {});
  }
}

</script>

<template>
  <DialogFrame
    :title="dialogTitle"
    :width="720"
    :height="phase === 'input' ? 240 : 620"
    :min-width="520"
    :min-height="200"
    auto-height
    @close="close"
  >
    <form v-if="phase === 'input'" @submit.prevent="start">
      <template v-if="mode === 'magnet'">
        <label for="add-value">{{ t("Adres magnet") }}</label>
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
          <button type="button" @click="fileInput?.click()">{{ t("Wybierz plik .torrent…") }}</button>
          <span class="file-name" :title="pickedName">{{ pickedName || t("Nie wybrano pliku") }}</span>
          <button v-if="pickedName" type="button" @click="clearPick">{{ t("Wyczyść") }}</button>
        </div>
        <p v-if="pickError" class="pick-error">{{ pickError }}</p>
      </template>

      <p class="hint">{{ t("Katalog pobierania:") }} {{ downloadDir || "—" }}</p>
      <p v-if="error" class="pick-error">{{ error }}</p>
      <div class="dialog-actions">
        <button type="button" @click="close">{{ t("Anuluj") }}</button>
        <button type="submit" class="primary" :disabled="busy || !sourceArgs()">
          {{ busy ? t("Pobieranie metadanych…") : t("Dalej") }}
        </button>
      </div>
    </form>

    <div v-else class="form">
      <p class="preview-status">
        {{ files.length > 0 ? `${t("Metadane gotowe")} · ${stateLabel(preview?.state)}` : t("Pobieranie metadanych…") }}
        <span v-if="files.length === 0" class="hint">({{ stateLabel(preview?.state) }})</span>
      </p>

      <div class="fields">
        <label for="add-category">{{ t("Kategoria") }}</label>
        <select id="add-category" v-model="category" @change="onCategoryChange">
          <option value="">{{ t("Bez kategorii") }}</option>
          <option v-for="entry in categories" :key="entry.name" :value="entry.name">
            {{ t(entry.name) }}
          </option>
        </select>
        <label for="add-destination">{{ t("Katalog docelowy") }}</label>
        <input
          id="add-destination"
          v-model="destination"
          class="grow"
          :placeholder="preview?.savePath || downloadDir || 'C:\\…'"
          autocomplete="off"
        />
        <button type="button" @click="browseDestination">{{ t("Przeglądaj…") }}</button>
      </div>

      <template v-if="phase === 'preview'">
        <FileSelectionTree
          v-if="metadataReady"
          :files="files"
          :selected="selected"
          default-collapsed
          @update:selected="selected = $event"
        />
        <div v-else class="file-tree-empty hint">{{ t("Pobieranie metadanych…") }}</div>

        <div class="option-section">
          <button type="button" class="option-head" :aria-expanded="openSection === 'advanced'" @click="toggleSection('advanced')">
            <span class="option-name">{{ t("Zaawansowane") }}</span>
            <span class="option-value">{{ advancedSummary }}</span>
            <span class="option-chevron" aria-hidden="true">{{ openSection === "advanced" ? "▾" : "▸" }}</span>
          </button>
          <div v-if="openSection === 'advanced'" class="option-body">
          <label class="check">
            <input v-model="advanced.superSeeding" type="checkbox" :disabled="busy" />{{ t("Seedowanie początkowe (initial seeding)") }}</label>
          <label class="check">
            <input v-model="advanced.sequential" type="checkbox" :disabled="busy" />{{ t("Pobieranie sekwencyjne (kawałki po kolei)") }}</label>
          <label class="check">
            <input v-model="advanced.disablePex" type="checkbox" :disabled="busy" />{{ t("Wyłącz Peer Exchange (PEX)") }}</label>
          <label class="check">
            <input v-model="advanced.disableDht" type="checkbox" :disabled="busy" />{{ t("Wyłącz DHT dla tego torrenta") }}</label>
          </div>
        </div>
        <div class="option-section">
          <button type="button" class="option-head" :aria-expanded="openSection === 'trackers'" @click="toggleSection('trackers')">
            <span class="option-name">{{ t("Trackery") }}</span>
            <span class="option-value">{{ trackersSummary }}</span>
            <span class="option-chevron" aria-hidden="true">{{ openSection === "trackers" ? "▾" : "▸" }}</span>
          </button>
          <div v-if="openSection === 'trackers'" class="option-body">
          <p v-if="trackers.length === 0" class="hint">{{ t("Brak trackerów w źródle. Możesz dodać własny announce URL.") }}</p>
          <ul v-else class="tracker-list">
            <li v-for="tracker in trackers" :key="tracker.url">
              <span class="tracker-url" :title="tracker.url">{{ tracker.url }}</span>
              <span v-if="tracker.tier > 0" class="hint">tier {{ tracker.tier }}</span>
            </li>
          </ul>
          <button
            type="button"
            class="small-button"
            :disabled="busy"
            @click="trackerEditorOpen = true"
          >{{ t("Edytuj trackery…") }}</button>
          <p class="hint">{{ t("Otwiera osobną listę; można wkleić całą zawartość naraz.") }}</p>
          </div>
        </div>

        <div class="option-section">
          <button type="button" class="option-head" :aria-expanded="openSection === 'limits'" @click="toggleSection('limits')">
            <span class="option-name">{{ t("Limity zadania") }}</span>
            <span class="option-value">{{ limitsSummary }}</span>
            <span class="option-chevron" aria-hidden="true">{{ openSection === "limits" ? "▾" : "▸" }}</span>
          </button>
          <div v-if="openSection === 'limits'" class="option-body">
          <div class="add-limits">
            <label>{{ t("↓ Pobieranie") }}<input
                v-model="limitDown"
                type="number"
                min="0"
                step="16"
                :disabled="busy"
                aria-label="Limit pobierania zadania w KiB/s"
              />
              KiB/s
            </label>
            <label>{{ t("↑ Wysyłanie") }}<input
                v-model="limitUp"
                type="number"
                min="0"
                step="16"
                :disabled="busy"
                :aria-label="t('Limit wysyłania zadania w KiB/s')"
              />
              KiB/s
            </label>
            <span class="hint">{{ t("0 = tylko limit sesji") }}</span>
          </div>
          </div>
        </div>

        <label class="check">
          <input v-model="paused" type="checkbox" />{{ t("Dodaj wstrzymane") }}</label>
        <p v-if="error" class="pick-error">{{ error }}</p>
        <div v-if="mode === 'magnet' && !metadataReady" class="metadata-progress">
          <span>{{ t("Pobieranie metadanych…") }}</span>
          <span class="metadata-bar" aria-hidden="true"><span class="metadata-fill"></span></span>
        </div>
        <div class="dialog-actions dialog-footer">
          <span
            class="footer-summary"
            :title="destination || preview?.savePath || downloadDir || ''"
          >{{ t("Wybrane") }}<b>{{ t("{done} z {total}").replace("{done}", String(selected.length)).replace("{total}", String(files.length)) }}</b> · <b>{{ formatBytes(chosenBytes) }}</b>
            · {{ preview?.savePath || downloadDir || "—" }}
          </span>
          <button type="button" :disabled="busy" @click="close">{{ t("Anuluj") }}</button>
          <button
            v-if="mode === 'magnet' && !metadataReady"
            type="button"
            :disabled="busy"
            @click="add(true)"
          >{{ t("Dodaj teraz") }}</button>
          <button type="button" class="primary" :disabled="busy || selected.length === 0" @click="add()">
            {{ busy ? t("Dodawanie…") : t("Dodaj do pobrania") }}
          </button>
        </div>
      </template>

      <template v-else>
        <p v-if="error" class="pick-error">{{ error }}</p>
        <div class="dialog-actions">
          <button type="button" @click="close">{{ t("Anuluj") }}</button>
        </div>
      </template>
    </div>

    <TrackerEditor
      v-if="trackerEditorOpen"
      :trackers="trackers"
      @close="trackerEditorOpen = false"
      @save="saveTrackers"
    />
  </DialogFrame>
</template>
