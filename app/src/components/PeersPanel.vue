<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { t } from "../i18n";
import { describeError, formatBytes, formatSpeed } from "../format";
import { invoke } from "../ipc";
import {
  DEFAULT_PEER_SORT,
  PEER_COLUMN_KEYS,
  peerFlagsTitle,
  sortPeers,
  type PeerColumnKey,
  type PeerSort,
} from "../peer-rows";
import type { PeerDto, TaskDto } from "../types";

const props = defineProps<{
  task: TaskDto | null;
}>();

const emit = defineEmits<{
  (event: "count", count: number): void;
}>();

const peers = ref<PeerDto[]>([]);
const loaded = ref(false);
let timer: number | null = null;
let polling = false;

/** Peers are polled only while this tab is mounted and a task is chosen. */
async function poll(): Promise<void> {
  const taskId = props.task?.taskId;
  if (!taskId || polling) return;
  polling = true;
  try {
    const next = await invoke<PeerDto[]>("peers", { taskId });
    // The selection may have moved while the answer was in flight.
    if (props.task?.taskId === taskId) {
      peers.value = next;
      loaded.value = true;
      emit("count", next.length);
    }
  } catch {
    // A failed poll keeps the last list; the next tick retries.
  } finally {
    polling = false;
  }
}

watch(
  () => props.task?.taskId,
  () => {
    peers.value = [];
    loaded.value = false;
    void poll();
  },
);

onMounted(() => {
  void poll();
  timer = window.setInterval(() => void poll(), 1000);
});
onUnmounted(() => {
  if (timer !== null) window.clearInterval(timer);
  window.removeEventListener("pointerdown", onWindowPointerDown);
  window.removeEventListener("keydown", onWindowKeydown);
});

/* ------------------------------------------------------------------ */
/* Columns: the app-wide rule — exact widths anchored left, headers    */
/* and values left-aligned, dragging a right edge moves only that      */
/* edge, right-click chooses visible columns, drag reorders.           */
/* ------------------------------------------------------------------ */

const PEER_COLUMN_LABELS: Record<PeerColumnKey, string> = {
  ip: "IP",
  port: t("Port"),
  connection: t("Połączenie"),
  flags: t("Flagi"),
  client: t("Klient"),
  progress: t("Postęp"),
  downloadRate: t("Pobieranie ↓"),
  uploadRate: t("Wysyłanie ↑"),
  downloaded: t("Pobrano"),
  uploaded: t("Wysłano"),
};
const PEER_COLUMN_DEFAULTS: Record<PeerColumnKey, number> = {
  ip: 150,
  port: 64,
  connection: 92,
  flags: 84,
  client: 180,
  progress: 76,
  downloadRate: 104,
  uploadRate: 104,
  downloaded: 92,
  uploaded: 92,
};
const PEER_COLUMNS_KEY = "anova.peer-columns-v1";

interface PeerColumnState {
  order: PeerColumnKey[];
  widths: Partial<Record<PeerColumnKey, number>>;
  hidden: PeerColumnKey[];
}

function loadPeerColumns(): PeerColumnState {
  const fallback: PeerColumnState = { order: [...PEER_COLUMN_KEYS], widths: {}, hidden: [] };
  try {
    const raw = localStorage.getItem(PEER_COLUMNS_KEY);
    if (!raw) return fallback;
    const parsed = JSON.parse(raw) as Partial<PeerColumnState>;
    const order = (parsed.order ?? []).filter((key) => PEER_COLUMN_KEYS.includes(key));
    for (const key of PEER_COLUMN_KEYS) {
      if (order.includes(key)) continue;
      const at = PEER_COLUMN_KEYS.indexOf(key);
      order.splice(Math.min(at, order.length), 0, key);
    }
    return {
      order,
      widths: parsed.widths ?? {},
      hidden: (parsed.hidden ?? []).filter((key) => PEER_COLUMN_KEYS.includes(key)),
    };
  } catch {
    return fallback;
  }
}

const columns = ref<PeerColumnState>(loadPeerColumns());

function storeColumns(): void {
  try {
    localStorage.setItem(PEER_COLUMNS_KEY, JSON.stringify(columns.value));
  } catch {
    // Layout persistence is best-effort.
  }
}

const visibleColumns = computed(() =>
  columns.value.order.filter((key) => !columns.value.hidden.includes(key)),
);

function columnWidth(key: PeerColumnKey): number {
  return columns.value.widths[key] ?? PEER_COLUMN_DEFAULTS[key];
}

const gridTemplate = computed(() =>
  visibleColumns.value.map((key) => `${columnWidth(key)}px`).join(" "),
);
const tableWidth = computed(
  () =>
    `${visibleColumns.value.reduce((sum, key) => sum + columnWidth(key), 0) +
      6 * visibleColumns.value.length}px`,
);

const sort = ref<PeerSort>({ ...DEFAULT_PEER_SORT });
const sortedPeers = computed(() => sortPeers(peers.value, sort.value));

/** Whole header cell sorts; a second click flips the direction. */
function sortBy(key: PeerColumnKey): void {
  const current = sort.value;
  sort.value = {
    key,
    direction: current.key === key && current.direction === "asc" ? "desc" : "asc",
  };
}

function onHeadCellPointerDown(key: PeerColumnKey, event: PointerEvent): void {
  const cell = event.currentTarget as HTMLElement;
  const rect = cell.getBoundingClientRect();
  if (event.clientX >= rect.right - 16) startResize(key, event);
}

function startResize(key: PeerColumnKey, event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  event.stopPropagation();
  const startX = event.clientX;
  const startWidth = columnWidth(key);
  const move = (moveEvent: PointerEvent): void => {
    columns.value = {
      ...columns.value,
      widths: {
        ...columns.value.widths,
        [key]: Math.min(600, Math.max(48, startWidth + moveEvent.clientX - startX)),
      },
    };
  };
  const finish = (): void => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", finish);
    storeColumns();
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", finish);
}

function onHeadMouseMove(event: MouseEvent): void {
  const cell = event.currentTarget as HTMLElement;
  const box = cell.getBoundingClientRect();
  document.body.style.cursor = event.clientX >= box.right - 16 ? "ew-resize" : "";
}

function onHeadMouseLeave(): void {
  document.body.style.cursor = "";
}

let dragColumn: PeerColumnKey | null = null;

function onColumnDragStart(key: PeerColumnKey, event: DragEvent): void {
  dragColumn = key;
  event.dataTransfer?.setData("text/plain", key);
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
}

function onColumnDrop(target: PeerColumnKey): void {
  if (!dragColumn || dragColumn === target) return;
  const order = [...columns.value.order];
  const from = order.indexOf(dragColumn);
  const to = order.indexOf(target);
  order.splice(from, 1);
  order.splice(to, 0, dragColumn);
  columns.value = { ...columns.value, order };
  dragColumn = null;
  storeColumns();
}

const columnMenu = ref<{ x: number; y: number } | null>(null);

function onHeadContextMenu(event: MouseEvent): void {
  event.preventDefault();
  columnMenu.value = {
    x: Math.min(event.clientX, window.innerWidth - 230),
    y: Math.min(event.clientY, window.innerHeight - 340),
  };
}

function toggleColumn(key: PeerColumnKey): void {
  const hidden = columns.value.hidden.includes(key)
    ? columns.value.hidden.filter((item) => item !== key)
    : [...columns.value.hidden, key];
  columns.value = { ...columns.value, hidden };
  storeColumns();
}

function resetColumns(): void {
  columns.value = { order: [...PEER_COLUMN_KEYS], widths: {}, hidden: [] };
  storeColumns();
  columnMenu.value = null;
}

function onWindowPointerDown(event: PointerEvent): void {
  const target = event.target as HTMLElement;
  if (!target.closest(".context-menu")) {
    columnMenu.value = null;
    peerMenu.value = null;
  }
}

function onWindowKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    columnMenu.value = null;
    peerMenu.value = null;
  }
}

onMounted(() => {
  window.addEventListener("pointerdown", onWindowPointerDown);
  window.addEventListener("keydown", onWindowKeydown);
});

/* ------------------------------------------------------------------ */
/* Row menu: copy the IP, or ban it for the whole session. The ban is  */
/* durable (bans.json) and managed in Settings; here it is one click   */
/* on the peer that annoyed you.                                       */
/* ------------------------------------------------------------------ */

const peerMenu = ref<{ x: number; y: number; ip: string } | null>(null);
const actionError = ref<string | null>(null);

function onRowContextMenu(peer: PeerDto, event: MouseEvent): void {
  event.preventDefault();
  if (!peer.ip) return;
  columnMenu.value = null;
  peerMenu.value = {
    x: Math.min(event.clientX, window.innerWidth - 230),
    y: Math.min(event.clientY, window.innerHeight - 120),
    ip: peer.ip,
  };
}

async function copyPeerIp(): Promise<void> {
  const ip = peerMenu.value?.ip;
  peerMenu.value = null;
  if (!ip) return;
  try {
    if (!navigator.clipboard) throw new Error("clipboard unavailable");
    await navigator.clipboard.writeText(ip);
    actionError.value = null;
  } catch (error) {
    actionError.value = `${t("Nie udało się skopiować IP")}: ${describeError(error)}`;
  }
}

async function banPeerIp(): Promise<void> {
  const ip = peerMenu.value?.ip;
  peerMenu.value = null;
  if (!ip) return;
  try {
    await invoke<string[]>("ban_peer", { ip });
    actionError.value = null;
    // Drop the banned rows now; the next poll tells the truth either way
    // (a peer the filter does not disconnect reappears within a second).
    peers.value = peers.value.filter((peer) => peer.ip !== ip);
    emit("count", peers.value.length);
  } catch (error) {
    actionError.value = `${t("Nie udało się zbanować IP")}: ${describeError(error)}`;
  }
}

function progressLabel(peer: PeerDto): string {
  return `${(peer.progressPermille / 10).toLocaleString("pl-PL", {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  })}%`;
}
</script>

<template>
  <div class="peers-pane">
    <p v-if="actionError" class="peer-action-error">{{ actionError }}</p>
    <p v-if="!task" class="empty">{{ t("Wybierz zadanie w tabeli.") }}</p>
    <p v-else-if="task.paused" class="empty">
      {{ t("Zadanie jest wstrzymane — brak połączonych uczestników.") }}
    </p>
    <p v-else-if="loaded && peers.length === 0" class="empty">
      {{ t("Brak połączonych uczestników.") }}
    </p>
    <div v-else class="peer-table" :style="{ width: tableWidth }">
      <div
        class="peer-head"
        role="presentation"
        :style="{ gridTemplateColumns: gridTemplate }"
        @contextmenu="onHeadContextMenu"
      >
        <span
          v-for="key in visibleColumns"
          :key="key"
          class="peer-head-cell"
          @dragover.prevent
          @drop="onColumnDrop(key)"
          @pointerdown="onHeadCellPointerDown(key, $event)"
          @mousemove="onHeadMouseMove"
          @mouseleave="onHeadMouseLeave"
        >
          <button
            type="button"
            class="tree-sort"
            draggable="true"
            @dragstart="onColumnDragStart(key, $event)"
            @click="sortBy(key)"
          >
            {{ PEER_COLUMN_LABELS[key]
            }}<span v-if="sort.key === key" class="sort-arrow">{{
              sort.direction === "asc" ? "↑" : "↓"
            }}</span>
          </button>
          <button
            type="button"
            class="column-grip"
            :aria-label="`${t('Zmień szerokość kolumny')} ${t(PEER_COLUMN_LABELS[key])}`"
            @pointerdown="startResize(key, $event)"
          />
        </span>
      </div>
      <ul class="peer-list">
        <li
          v-for="peer in sortedPeers"
          :key="`${peer.ip}:${peer.port}`"
          class="peer-row"
          :style="{ gridTemplateColumns: gridTemplate }"
          @contextmenu="onRowContextMenu(peer, $event)"
        >
          <span v-for="key in visibleColumns" :key="key" class="peer-cell">
            <template v-if="key === 'ip'">{{ peer.ip || "—" }}</template>
            <template v-else-if="key === 'port'">{{ peer.port || "—" }}</template>
            <template v-else-if="key === 'connection'">{{ peer.connection }}</template>
            <span
              v-else-if="key === 'flags'"
              class="peer-flags"
              :title="peerFlagsTitle(peer.flags)"
              >{{ peer.flags }}</span
            >
            <span v-else-if="key === 'client'" class="peer-client" :title="peer.client">{{
              peer.client || "—"
            }}</span>
            <template v-else-if="key === 'progress'">{{ progressLabel(peer) }}</template>
            <span
              v-else-if="key === 'downloadRate'"
              :class="['rate-down', { active: peer.downloadRate > 0 }]"
              >{{ formatSpeed(peer.downloadRate) }}</span
            >
            <span
              v-else-if="key === 'uploadRate'"
              :class="['rate-up', { active: peer.uploadRate > 0 }]"
              >{{ formatSpeed(peer.uploadRate) }}</span
            >
            <template v-else-if="key === 'downloaded'">{{
              formatBytes(peer.downloadedBytes)
            }}</template>
            <template v-else-if="key === 'uploaded'">{{
              formatBytes(peer.uploadedBytes)
            }}</template>
          </span>
        </li>
      </ul>
    </div>
    <div
      v-if="peerMenu"
      class="context-menu"
      role="menu"
      :style="{ left: `${peerMenu.x}px`, top: `${peerMenu.y}px` }"
      @click.stop
    >
      <button type="button" role="menuitem" @click="copyPeerIp">
        {{ t("Kopiuj IP") }} {{ peerMenu.ip }}
      </button>
      <button type="button" role="menuitem" class="danger" @click="banPeerIp">
        {{ t("Zbanuj IP") }}
      </button>
    </div>
    <div
      v-if="columnMenu"
      class="context-menu"
      role="menu"
      :style="{ left: `${columnMenu.x}px`, top: `${columnMenu.y}px` }"
      @click.stop
    >
      <button
        v-for="key in PEER_COLUMN_KEYS"
        :key="key"
        type="button"
        role="menuitemcheckbox"
        :aria-checked="!columns.hidden.includes(key)"
        @click="toggleColumn(key)"
      >
        {{ columns.hidden.includes(key) ? "☐" : "☑" }} {{ PEER_COLUMN_LABELS[key] }}
      </button>
      <button type="button" role="menuitem" @click="resetColumns">
        {{ t("Przywróć domyślne kolumny") }}
      </button>
    </div>
  </div>
</template>
