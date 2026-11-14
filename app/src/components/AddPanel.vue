<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import DialogFrame from "./DialogFrame.vue";
import {
  buildFileTree,
  defaultSelection,
  folderSelectionState,
  indicesForRows,
  selectedBytes,
  toggleIndices,
  visibleTreeRows,
  type TreeRow,
  type TreeSort,
} from "../file-tree";
import { describeError, formatBytes, stateLabel } from "../format";
import { invoke } from "../ipc";
import type {
  AddOutcomeDto,
  AdvancedOptionsDto,
  PreviewDto,
  PreviewStartDto,
  TrackerDto,
} from "../types";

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
const highlighted = ref<Set<string>>(new Set());
const collapsed = ref<Set<string>>(new Set());
const treeSort = ref<TreeSort>({ key: "name", direction: "asc" });
const paused = ref(false);
const advanced = ref<AdvancedOptionsDto>({
  superSeeding: false,
  disablePex: false,
  disableDht: false,
});
const trackers = ref<TrackerDto[]>([]);
const trackerDraft = ref("");
const trackersReady = ref(false);
const error = ref("");
const busy = ref(false);

const treeList = ref<HTMLElement | null>(null);
const marquee = ref<{ left: number; top: number; width: number; height: number } | null>(null);

interface TreeDrag {
  pointerId: number;
  startX: number;
  startY: number;
  rowKey: string | null;
  additive: boolean;
  moved: boolean;
  base: Set<string>;
}
let treeDrag: TreeDrag | null = null;
let treeReady = false;

let previewId: string | null = null;
let pollTimer: number | undefined;
/** True once the handle is committed or gone: unmount must not cancel it. */
let settled = false;
let unmounted = false;

const files = computed(() => preview.value?.files ?? []);
const tree = computed(() => buildFileTree(files.value, treeSort.value));
const visibleTree = computed(() => visibleTreeRows(tree.value, collapsed.value));
const chosenBytes = computed(() => selectedBytes(files.value, selected.value));
const dialogTitle = computed(() =>
  phase.value === "preview"
    ? "Wybierz pliki do pobrania"
    : props.mode === "magnet"
      ? "Dodaj magnet"
      : "Dodaj plik .torrent",
);

onMounted(() => input.value?.focus());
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
  highlighted.value = new Set();
  collapsed.value = new Set();
  treeSort.value = { key: "name", direction: "asc" };
  advanced.value = { superSeeding: false, disablePex: false, disableDht: false };
  trackers.value = [];
  trackerDraft.value = "";
  trackersReady.value = false;
  marquee.value = null;
  treeDrag = null;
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
      pickError.value = "Ten plik jest pusty.";
      return;
    }
    pickedBytes.value = Array.from(bytes);
    pickedName.value = file.name;
    // The .torrent already carries its metadata, so choosing it opens the file
    // picker directly instead of asking the user to confirm the same file again.
    if (props.mode === "torrent") await start();
  } catch (caught) {
    pickError.value = `Nie udało się odczytać pliku: ${String(caught)}`;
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
        // Classic clients show the root content first; opening a folder is a
        // deliberate action, not the default state.
        collapsed.value = new Set(
          buildFileTree(status.files)
            .filter((row) => row.folder)
            .map((row) => row.key),
        );
        treeReady = true;
      }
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
      advanced: advanced.value,
      trackers: trackers.value,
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

function addTracker(): void {
  const url = trackerDraft.value.trim();
  if (!url || trackers.value.some((tracker) => tracker.url === url)) return;
  trackers.value = [...trackers.value, { url, tier: 0 }];
  trackerDraft.value = "";
}

function removeTracker(index: number): void {
  trackers.value = trackers.value.filter((_, current) => current !== index);
}

function isCollapsed(row: TreeRow): boolean {
  return collapsed.value.has(row.key);
}

function toggleCollapse(row: TreeRow): void {
  const next = new Set(collapsed.value);
  if (next.has(row.key)) next.delete(row.key);
  else next.add(row.key);
  collapsed.value = next;
}

function sortBy(key: TreeSort["key"]): void {
  const current = treeSort.value;
  treeSort.value = {
    key,
    direction: current.key === key && current.direction === "asc" ? "desc" : "asc",
  };
}

function isHighlighted(row: TreeRow): boolean {
  return highlighted.value.has(row.key);
}

function selectRow(row: TreeRow, additive: boolean): void {
  const next = new Set(additive ? highlighted.value : []);
  if (additive && next.has(row.key)) next.delete(row.key);
  else next.add(row.key);
  highlighted.value = next;
}

/**
 * A tick on a highlighted row applies its new state to the whole highlighted
 * group (folders contribute their descendants). A tick outside the group only
 * changes that row, exactly as the agreed selection mechanic describes.
 */
function applyCheckbox(row: TreeRow, checked: boolean): void {
  const group = highlighted.value.has(row.key)
    ? indicesForRows(tree.value, highlighted.value)
    : row.indices;
  selected.value = toggleIndices(selected.value, group, checked);
}

function onTreePointerDown(event: PointerEvent): void {
  if (event.button !== 0) return;
  const list = treeList.value;
  if (!list) return;
  const target = event.target as HTMLElement;
  if (target.closest("input, button")) return;
  const box = list.getBoundingClientRect();
  // A press on the scrollbar must scroll, not start a marquee.
  if (event.clientX >= box.left + list.clientWidth || event.clientY >= box.top + list.clientHeight) {
    return;
  }
  treeDrag = {
    pointerId: event.pointerId,
    startX: event.clientX,
    startY: event.clientY,
    rowKey: target.closest<HTMLElement>("[data-row-key]")?.dataset.rowKey ?? null,
    additive: event.ctrlKey || event.metaKey,
    moved: false,
    base: new Set(highlighted.value),
  };
  list.setPointerCapture(event.pointerId);
}

function onTreePointerMove(event: PointerEvent): void {
  const state = treeDrag;
  const list = treeList.value;
  if (!state || !list || state.pointerId !== event.pointerId) return;
  const dx = event.clientX - state.startX;
  const dy = event.clientY - state.startY;
  if (!state.moved && Math.hypot(dx, dy) < 4) return;
  state.moved = true;
  document.body.classList.add("marquee-select");

  const box = list.getBoundingClientRect();
  const left = Math.min(state.startX, event.clientX);
  const top = Math.min(state.startY, event.clientY);
  const right = Math.max(state.startX, event.clientX);
  const bottom = Math.max(state.startY, event.clientY);
  marquee.value = {
    left: left - box.left + list.scrollLeft,
    top: top - box.top + list.scrollTop,
    width: right - left,
    height: bottom - top,
  };

  const next = new Set(state.additive ? state.base : []);
  for (const element of list.querySelectorAll<HTMLElement>("[data-row-key]")) {
    const row = element.getBoundingClientRect();
    if (row.right >= left && row.left <= right && row.bottom >= top && row.top <= bottom) {
      const key = element.dataset.rowKey;
      if (key) next.add(key);
    }
  }
  highlighted.value = next;
}

function finishTreeDrag(): void {
  treeDrag = null;
  marquee.value = null;
  document.body.classList.remove("marquee-select");
}

function onTreePointerUp(event: PointerEvent): void {
  const state = treeDrag;
  const list = treeList.value;
  if (!state || !list || state.pointerId !== event.pointerId) return;
  finishTreeDrag();
  if (list.hasPointerCapture(event.pointerId)) list.releasePointerCapture(event.pointerId);
  // A press without movement is a click: select that row or clear the group.
  if (state.moved) return;
  if (state.rowKey) {
    const row = tree.value.find((entry) => entry.key === state.rowKey);
    if (row) selectRow(row, event.ctrlKey || event.metaKey);
  } else {
    highlighted.value = new Set();
  }
}

function onTreePointerCancel(event: PointerEvent): void {
  if (!treeDrag || treeDrag.pointerId !== event.pointerId) return;
  finishTreeDrag();
}

function selectAll(): void {
  selected.value = defaultSelection(files.value);
}
</script>

<template>
  <DialogFrame
    :title="dialogTitle"
    :width="720"
    :height="620"
    :min-width="520"
    :min-height="380"
    @close="close"
  >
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
        <div class="preview-summary">
          <span>
            Wybrane pliki: <b>{{ selected.length }} z {{ files.length }}</b>
          </span>
          <span>
            Pozostało do pobrania: <b>{{ formatBytes(chosenBytes) }}</b>
          </span>
        </div>

        <div
          ref="treeList"
          class="file-tree"
          role="tree"
          aria-label="Pliki torrenta"
          @pointerdown="onTreePointerDown"
          @pointermove="onTreePointerMove"
          @pointerup="onTreePointerUp"
          @pointercancel="onTreePointerCancel"
        >
          <div class="tree-head" role="presentation">
            <span></span>
            <span></span>
            <button type="button" class="tree-sort" @click="sortBy('name')">
              Nazwa<span v-if="treeSort.key === 'name'" class="sort-arrow">{{
                treeSort.direction === "asc" ? "▲" : "▼"
              }}</span>
            </button>
            <button type="button" class="tree-sort num" @click="sortBy('size')">
              Rozmiar<span v-if="treeSort.key === 'size'" class="sort-arrow">{{
                treeSort.direction === "asc" ? "▲" : "▼"
              }}</span>
            </button>
          </div>

          <div
            v-for="row in visibleTree"
            :key="row.key"
            :data-row-key="row.key"
            :class="['tree-row', { 'row-selected': isHighlighted(row) }]"
            role="treeitem"
            :aria-level="row.depth + 1"
            :aria-selected="isHighlighted(row)"
            :style="{ paddingLeft: `${8 + row.depth * 14}px` }"
          >
            <button
              v-if="row.folder"
              type="button"
              class="twisty"
              :aria-expanded="!isCollapsed(row)"
              :aria-label="`${isCollapsed(row) ? 'Rozwiń' : 'Zwiń'} ${row.name}`"
              @click.stop="toggleCollapse(row)"
            >
              {{ isCollapsed(row) ? "▸" : "▾" }}
            </button>
            <span v-else class="twisty" aria-hidden="true"></span>
            <input
              type="checkbox"
              :checked="
                row.folder
                  ? folderSelectionState(row, selected) === 'all'
                  : selected.includes(row.indices[0])
              "
              :indeterminate.prop="row.folder && folderSelectionState(row, selected) === 'partial'"
              :aria-label="row.name"
              @click.stop
              @change="applyCheckbox(row, ($event.target as HTMLInputElement).checked)"
            />
            <span class="tree-name" :title="row.name">
              {{ row.name }}<span v-if="row.folder" class="tree-count"> · {{ row.indices.length }}</span>
            </span>
            <span class="num">{{ formatBytes(row.size) }}</span>
          </div>

          <div v-if="marquee" class="marquee" :style="marquee" aria-hidden="true"></div>
        </div>

        <div class="tree-actions">
          <button type="button" @click="selectAll">Zaznacz wszystko</button>
          <button type="button" @click="selected = []">Odznacz wszystko</button>
          <span class="spacer"></span>
          <span class="hint">wiersze: {{ highlighted.size }} · przeciągnij lub Ctrl+klik</span>
        </div>

        <fieldset class="advanced">
          <legend>Zaawansowane</legend>
          <label class="check">
            <input v-model="advanced.superSeeding" type="checkbox" :disabled="busy" />
            Seedowanie początkowe (initial seeding)
          </label>
          <label class="check">
            <input v-model="advanced.disablePex" type="checkbox" :disabled="busy" />
            Wyłącz Peer Exchange (PEX)
          </label>
          <label class="check">
            <input v-model="advanced.disableDht" type="checkbox" :disabled="busy" />
            Wyłącz DHT dla tego torrenta
          </label>
        </fieldset>
        <fieldset class="advanced">
          <legend>Trackery</legend>
          <p v-if="trackers.length === 0" class="hint">
            Brak trackerów w źródle. Możesz dodać własny announce URL.
          </p>
          <ul v-else class="tracker-list">
            <li v-for="(tracker, index) in trackers" :key="tracker.url">
              <span class="tracker-url" :title="tracker.url">{{ tracker.url }}</span>
              <span v-if="tracker.tier > 0" class="hint">tier {{ tracker.tier }}</span>
              <button type="button" :disabled="busy" @click="removeTracker(index)">Usuń</button>
            </li>
          </ul>
          <div class="tracker-add">
            <input
              v-model="trackerDraft"
              placeholder="udp://tracker.example:6969/announce"
              autocomplete="off"
              aria-label="Nowy tracker"
              @keydown.enter.prevent="addTracker"
            />
            <button type="button" :disabled="busy" @click="addTracker">Dodaj tracker</button>
          </div>
          <p class="hint">Lista jest pełna: usunięcie wpisu usuwa tracker z zadania.</p>
        </fieldset>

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
  </DialogFrame>
</template>
