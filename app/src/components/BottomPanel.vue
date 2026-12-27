<script setup lang="ts">
import { lang, t } from "../i18n";
import { computed, ref, watch } from "vue";
import FileSelectionTree from "./FileSelectionTree.vue";
import PeersPanel from "./PeersPanel.vue";
import {
  agoLabel,
  etaLabel,
  formatBytes,
  formatSpeed,
  progressLabel,
  stateLabel,
  trackerStateLabel,
  trackerStateTone,
} from "../format";
import {
  clickSelection,
  emptySelection,
  pruneSelection,
  selectOnly,
  type SelectionState,
} from "../task-selection";
import { sortTrackerRows, trackerCountLabel, type TrackerRow } from "../tracker-rows";
import {
  ACTIVITY_CATEGORIES,
  ACTIVITY_LEVELS,
  DEFAULT_ACTIVITY_CATEGORIES,
  activityTimeLabel,
  categoryLabel,
  filterActivity,
} from "../activity";
import type { ActivityCategory, ActivityEventDto, ActivityLevel, LimitsDto, TaskDto } from "../types";

const props = defineProps<{
  task: TaskDto | null;
  activity: ActivityEventDto[];
}>();

const emit = defineEmits<{
  (event: "selection", selected: number[]): void;
  (event: "priority", indices: number[], priority: number): void;
  (event: "open-file", path: string, reveal: boolean, downloaded: number, size: number): void;
  (event: "limits", limits: LimitsDto): void;
  (event: "edit-trackers"): void;
  (event: "remove-trackers", urls: string[]): void;
}>();

const tab = ref<"files" | "summary" | "trackers" | "peers" | "activity">("files");
// The Peers badge follows the filtered list once it has loaded; before
// that it shows the snapshot's connected-peer count.
const peersListCount = ref<number | null>(null);
watch(
  () => props.task?.taskId,
  () => {
    peersListCount.value = null;
  },
);

// Activity filters: calm by default, peers/pieces opt-in.
const activityCategories = ref<Set<ActivityCategory>>(new Set(DEFAULT_ACTIVITY_CATEGORIES));
const activityLevels = ref<Set<ActivityLevel>>(new Set(["info", "warning", "error"]));

function toggleCategory(category: ActivityCategory): void {
  const next = new Set(activityCategories.value);
  if (next.has(category)) next.delete(category);
  else next.add(category);
  activityCategories.value = next;
}

function toggleLevel(level: ActivityLevel): void {
  const next = new Set(activityLevels.value);
  if (next.has(level)) next.delete(level);
  else next.add(level);
  activityLevels.value = next;
}

const activityShown = computed(() =>
  filterActivity(
    props.activity,
    props.task?.taskId ?? null,
    activityCategories.value,
    activityLevels.value,
  ),
);
// The tab badge counts entries that want attention (warnings and errors),
// not every aggregated row: a calm log should read as a small number.
const activityAttention = computed(
  () =>
    props.activity.filter(
      (entry) =>
        (entry.taskId === null || entry.taskId === props.task?.taskId) &&
        entry.level !== "info",
    ).length,
);
const draft = ref<number[]>([]);
const limitDown = ref("0");
const limitUp = ref("0");
// Snapshot updates must not overwrite a limit field being edited.
const limitDownDirty = ref(false);
const limitUpDirty = ref(false);

watch(
  () => props.task?.files,
  (files) => {
    draft.value = (files ?? []).filter((file) => file.selected).map((file) => file.index);
  },
  { immediate: true, deep: true },
);

watch(
  () => [props.task?.taskId, props.task?.limits] as const,
  ([, limits], previous) => {
    const taskChanged = previous === undefined || previous[0] !== props.task?.taskId;
    if (taskChanged || !limitDownDirty.value) {
      limitDown.value = String(Math.round((limits?.downloadBps ?? 0) / 1024));
    }
    if (taskChanged || !limitUpDirty.value) {
      limitUp.value = String(Math.round((limits?.uploadBps ?? 0) / 1024));
    }
    if (taskChanged) {
      limitDownDirty.value = false;
      limitUpDirty.value = false;
    }
  },
  { immediate: true, deep: true },
);

const editable = computed(() => (props.task?.files.length ?? 0) > 0);

/** Tracker list joined with alert statuses by URL; a status whose tracker
 * is not in the list (source trackers before an edit) still gets a row. */
const trackerRows = computed<TrackerRow[]>(() => {
  const task = props.task;
  if (!task) return [];
  const statuses = new Map((task.trackerStatuses ?? []).map((status) => [status.url, status]));
  const rows: TrackerRow[] = task.trackers.map((tracker) => ({
    url: tracker.url,
    tier: tracker.tier,
    status: statuses.get(tracker.url) ?? null,
  }));
  for (const status of task.trackerStatuses ?? []) {
    if (!rows.some((row) => row.url === status.url)) {
      rows.push({ url: status.url, tier: null, status });
    }
  }
  return sortTrackerRows(rows);
});

// Tracker multi-selection, reusing the task-list model with URLs as ids.
const trackerSelection = ref<SelectionState>(emptySelection());
const trackerMenu = ref<{ x: number; y: number } | null>(null);
const trackerPane = ref<HTMLElement | null>(null);

watch(
  () => props.task?.taskId,
  () => {
    trackerSelection.value = emptySelection();
    trackerMenu.value = null;
  },
);

watch(trackerRows, (rows) => {
  trackerSelection.value = pruneSelection(
    trackerSelection.value,
    rows.map((row) => row.url),
  );
});

function onTrackerClick(event: MouseEvent, url: string): void {
  trackerMenu.value = null;
  trackerSelection.value = clickSelection(
    trackerSelection.value,
    trackerRows.value.map((row) => row.url),
    url,
    { ctrl: event.ctrlKey || event.metaKey, shift: event.shiftKey },
  );
  // Focus the pane so Delete means trackers, not tasks.
  trackerPane.value?.focus();
}

function onTrackerContextMenu(event: MouseEvent, url: string): void {
  event.preventDefault();
  if (!trackerSelection.value.ids.includes(url)) {
    trackerSelection.value = selectOnly(url);
  }
  trackerPane.value?.focus();
  trackerMenu.value = {
    x: Math.max(4, Math.min(event.clientX, window.innerWidth - 250)),
    y: Math.max(4, Math.min(event.clientY, window.innerHeight - 90)),
  };
}

function removeSelectedTrackers(): void {
  const urls = trackerSelection.value.ids;
  trackerMenu.value = null;
  if (urls.length === 0) return;
  trackerSelection.value = emptySelection();
  emit("remove-trackers", urls);
}

/**
 * Delete inside the tracker pane removes trackers. stopPropagation keeps
 * the window-level task Delete in App.vue from also firing; when focus is
 * anywhere else, this handler never runs and Delete still means tasks.
 */
function onTrackerPaneKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    trackerMenu.value = null;
    return;
  }
  if (event.key !== "Delete" || trackerSelection.value.ids.length === 0) return;
  const target = event.target as HTMLElement | null;
  if (
    target instanceof HTMLInputElement ||
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement ||
    target?.isContentEditable === true
  ) {
    return;
  }
  event.preventDefault();
  event.stopPropagation();
  removeSelectedTrackers();
}

const nowSeconds = computed(() => Math.floor(Date.now() / 1000));

function commit(next: number[]): void {
  if (!editable.value) return;
  draft.value = next;
  emit("selection", next);
}

function applyLimits(): void {
  limitDownDirty.value = false;
  limitUpDirty.value = false;
  emit("limits", {
    downloadBps: Math.max(0, Math.round(Number(limitDown.value) * 1024)) || 0,
    uploadBps: Math.max(0, Math.round(Number(limitUp.value) * 1024)) || 0,
  });
}
</script>

<template>
  <section class="bottom">
    <div class="tabs" role="tablist">
      <button type="button" role="tab" :aria-selected="tab === 'files'" @click="tab = 'files'">{{ t("Pliki") }}</button>
      <button type="button" role="tab" :aria-selected="tab === 'summary'" @click="tab = 'summary'">{{ t("Podsumowanie") }}</button>
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'trackers'"
        @click="tab = 'trackers'"
      >{{ t("Trackery") }}<span class="count">{{ task?.trackers.length ?? 0 }}</span>
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'peers'"
        @click="tab = 'peers'"
      >{{ t("Uczestnicy") }}<span class="count">{{ peersListCount ?? task?.peers ?? 0 }}</span>
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="tab === 'activity'"
        @click="tab = 'activity'"
      >{{ t("Aktywność") }}<span v-if="activityAttention > 0" class="count">{{ activityAttention }}</span>
      </button>
    </div>

    <div v-if="tab === 'files'" class="panel-scroll">
      <p v-if="!task" class="empty">{{ t("Wybierz zadanie w tabeli.") }}</p>
      <p v-else-if="task.files.length === 0" class="empty">
        {{ t("Metadane jeszcze nie dotarły") }} ({{ stateLabel(task.state) }}). {{ t("Lista plików pojawi się po ich odebraniu; do tego czasu nic nie jest pobierane.") }}
      </p>
      <FileSelectionTree
        v-else
        :key="task.taskId"
        class="files-tree"
        :files="task.files"
        :selected="draft"
        default-collapsed
        priorities
        @update:selected="commit"
        @priority="(indices, priority) => emit('priority', indices, priority)"
        @open="(row, reveal) => emit('open-file', row.path, reveal, row.downloaded, row.size)"
      />
    </div>

    <div v-else-if="tab === 'summary'" class="panel-scroll">
      <p v-if="!task" class="empty">{{ t("Wybierz zadanie w tabeli.") }}</p>
      <div v-else class="summary-grid">
        <div class="summary-item"><span>{{ t("Stan") }}</span><b>{{ stateLabel(task.state) }}</b></div>
        <div class="summary-item"><span>{{ t("Postęp") }}</span><b>{{ progressLabel(task) }}</b></div>
        <div class="summary-item"><span>{{ t("Rozmiar") }}</span><b>{{ formatBytes(task.totalBytes) }}</b></div>
        <div class="summary-item">
          <span>{{ t("Pozostało") }}</span><b>{{ etaLabel(task) }}</b>
        </div>
        <div class="summary-item">
          <span>{{ t("Pobrano") }}</span><b>{{ formatBytes(task.downloadedBytes) }}</b>
        </div>
        <div class="summary-item">
          <span>{{ t("Wysłano") }}</span><b>{{ formatBytes(task.uploadedBytes) }}</b>
        </div>
        <div class="summary-item">
          <span>{{ t("Prędkości") }}</span>
          <b>
            <span :class="['rate-down', { active: task.downloadRate > 0 }]">
              ↓ {{ formatSpeed(task.downloadRate) }}
            </span>
            ·
            <span :class="['rate-up', { active: task.uploadRate > 0 }]">
              ↑ {{ formatSpeed(task.uploadRate) }}
            </span>
          </b>
        </div>
        <div class="summary-item">
          <span>{{ t("Seed / peery / leech") }}</span>
          <b>{{ task.seeds }} / {{ task.peers }} / {{ task.leechers }}</b>
        </div>
        <div class="summary-item">
          <span>Ratio</span>
          <b>
            {{
              task.downloadedBytes > 0
                ? (task.uploadedBytes / task.downloadedBytes).toLocaleString("pl-PL", {
                    minimumFractionDigits: 2,
                    maximumFractionDigits: 2,
                  })
                : "—"
            }}
          </b>
        </div>
        <div class="summary-item">
          <span>{{ t("Wybrane") }}</span>
          <b>{{ t("{done} z {total}").replace("{done}", formatBytes(task.wantedDoneBytes)).replace("{total}", formatBytes(task.wantedBytes)) }}</b>
        </div>
        <div class="summary-item">
          <span>{{ t("Kategoria") }}</span><b>{{ task.category ?? "—" }}</b>
        </div>
        <div class="summary-item">
          <span>{{ t("Trackery działające") }}</span>
          <b>{{ task.trackerStatuses.filter((status) => status.state === "working").length }} / {{ task.trackers.length }}</b>
        </div>
        <div class="summary-item">
          <span>{{ t("Kawałki") }}</span>
          <b>{{ task.pieceCount > 0 ? `${task.pieceCount.toLocaleString("pl-PL")} × ${formatBytes(task.pieceLength)}` : "—" }}</b>
        </div>
        <div class="summary-item">
          <span>{{ t("Dodano") }}</span>
          <b>{{ task.addedAtMs > 0 ? new Date(task.addedAtMs).toLocaleString(lang === "pl" ? "pl-PL" : "en-GB", { dateStyle: "medium", timeStyle: "short" }) : "—" }}</b>
        </div>
        <div class="summary-item wide">
          <span>{{ t("Katalog") }}</span><b :title="task.savePath">{{ task.savePath }}</b>
        </div>
        <div v-if="task.infoHash" class="summary-item wide">
          <span>Info-hash</span><b :title="task.infoHash">{{ task.infoHash }}</b>
        </div>
      </div>
    </div>

    <div v-else-if="tab === 'trackers'" class="panel-scroll">
      <p v-if="!task" class="empty">{{ t("Wybierz zadanie w tabeli.") }}</p>
      <div
        v-else
        ref="trackerPane"
        class="tracker-pane"
        tabindex="0"
        @keydown="onTrackerPaneKeydown"
        @click="trackerMenu = null"
      >
        <div class="tracker-head">
          <span class="hint">
            {{ task.trackers.length }} {{ t("trackerów dla tego zadania") }}{{
              trackerSelection.ids.length > 1
                ? ` · ${t("zaznaczone")}: ${trackerSelection.ids.length}`
                : ""
            }}
          </span>
          <button type="button" @click="emit('edit-trackers')">{{ t("Edytuj trackery…") }}</button>
        </div>
        <p v-if="trackerRows.length === 0" class="empty">
          {{ t("Brak trackerów. To zadanie korzysta tylko z DHT, PEX lub peerów przekazanych przez magnet.") }}
        </p>
        <div v-if="trackerRows.length > 0" class="tracker-columns" aria-hidden="true">
          <span>{{ t("Tracker") }}</span>
          <span>{{ t("Stan") }}</span>
          <span>{{ t("Peery") }}</span>
          <span>{{ t("Aktualizacja") }}</span>
        </div>
        <ul v-if="trackerRows.length > 0" class="tracker-detail-list">
          <li
            v-for="row in trackerRows"
            :key="row.url"
            :class="[
              'tracker-row',
              {
                selected: trackerSelection.ids.includes(row.url),
                active: trackerSelection.active === row.url,
              },
            ]"
            @click.stop="onTrackerClick($event, row.url)"
            @contextmenu="onTrackerContextMenu($event, row.url)"
          >
            <span class="tracker-main">
              <span
                :class="['dot', trackerStateTone(row.status?.state)]"
                aria-hidden="true"
              ></span>
              <span class="tracker-text">
                <span class="tracker-url" :title="row.url">{{ row.url }}</span>
              <span
                v-if="row.status?.message"
                :class="['tracker-message', trackerStateTone(row.status?.state)]"
              >
                  {{ t(row.status.message) }}
                </span>
              </span>
            </span>
            <span :class="['tracker-state', trackerStateTone(row.status?.state)]">
              {{ trackerStateLabel(row.status?.state) }}
            </span>
            <span class="tracker-num" :title="t('Peerzy z ostatniego announce')">
              {{ row.status?.peers ?? "—" }}
            </span>
            <span class="tracker-num dim" :title="t('Ostatnia aktualizacja')">
              {{ row.status ? agoLabel(row.status.updatedAt, nowSeconds) : "—" }}
            </span>
          </li>
        </ul>
        <div
          v-if="trackerMenu"
          class="context-menu"
          role="menu"
          :style="{ left: `${trackerMenu.x}px`, top: `${trackerMenu.y}px` }"
          @click.stop
        >
          <button type="button" role="menuitem" class="danger" @click="removeSelectedTrackers">
            {{ t("Usuń") }} {{ trackerCountLabel(trackerSelection.ids.length) }}
          </button>
        </div>
      </div>
    </div>

    <div v-else-if="tab === 'peers'" class="panel-scroll">
      <PeersPanel :task="task" @count="peersListCount = $event" />
    </div>

    <div v-else class="activity-pane">
      <div class="activity-filters" role="group" :aria-label="t('Filtry aktywności')">
        <span class="filter-group-label">{{ t("Kategorie") }}</span>
        <button
          v-for="category in ACTIVITY_CATEGORIES"
          :key="category.id"
          type="button"
          :class="['filter-pill', { on: activityCategories.has(category.id) }]"
          :aria-pressed="activityCategories.has(category.id)"
          @click="toggleCategory(category.id)"
        >
          {{ t(category.label) }}
        </button>
        <span class="filter-sep" aria-hidden="true"></span>
        <span class="filter-group-label">{{ t("Poziomy") }}</span>
        <button
          v-for="level in ACTIVITY_LEVELS"
          :key="level.id"
          type="button"
          :class="['filter-pill', { on: activityLevels.has(level.id) }]"
          :aria-pressed="activityLevels.has(level.id)"
          @click="toggleLevel(level.id)"
        >
          {{ t(level.label) }}
        </button>
      </div>
      <div class="panel-scroll log">
        <p v-if="activityShown.length === 0" class="empty">{{ t("Brak zdarzeń dla wybranych filtrów.") }}</p>
        <div
          v-for="entry in activityShown"
          :key="entry.id"
          :class="['line', entry.level]"
        >
          <span class="activity-time">{{ activityTimeLabel(entry.lastAt) }}</span>
          <span :class="['activity-cat', entry.category]">{{ t(categoryLabel(entry.category)) }}</span>
          <span class="activity-text">{{ t(entry.message) }}</span>
          <span v-if="entry.count > 1" class="activity-count">×{{ entry.count }}</span>
        </div>
      </div>
    </div>

    <div v-if="task" class="task-limits">
      <span class="label">{{ t("Limity zadania") }}</span>
      <label>
        <span class="rate-down">↓</span>
        <input
          v-model="limitDown"
          type="number"
          @input="limitDownDirty = true"
          min="0"
          step="16"
          aria-label="Limit pobierania zadania w KiB/s"
        />
        KiB/s
      </label>
      <label>
        <span class="rate-up">↑</span>
        <input
          v-model="limitUp"
          type="number"
          @input="limitUpDirty = true"
          min="0"
          step="16"
          :aria-label="t('Limit wysyłania zadania w KiB/s')"
        />
        KiB/s
      </label>
      <button type="button" @click="applyLimits">{{ t("Zastosuj") }}</button>
      <span class="hint">{{ t("0 = tylko limit sesji") }}</span>
    </div>
  </section>
</template>
