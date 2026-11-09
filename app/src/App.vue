<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import AddPanel from "./components/AddPanel.vue";
import BottomPanel from "./components/BottomPanel.vue";
import SettingsPanel from "./components/SettingsPanel.vue";
import TaskTable from "./components/TaskTable.vue";
import TitleBar from "./components/TitleBar.vue";
import { describeError, formatRate, formatSpeed, taskTitle } from "./format";
import { currentWindow, hasTauri, invoke, snapshot, subscribe, type ResizeDirection } from "./ipc";
import { applyTheme, cacheTheme, cachedTheme, DEFAULT_THEME, type ThemeId } from "./theme";
import type {
  AddOutcomeDto,
  DiagnosticsDto,
  EventEnvelope,
  LimitsDto,
  LogEntry,
  SettingsDto,
  SnapshotDto,
  TaskDto,
} from "./types";

const available = hasTauri();

const tasks = ref<TaskDto[]>([]);
const sequence = ref(0);
const limits = ref<LimitsDto>({ downloadBps: 0, uploadBps: 0 });
const settings = ref<SettingsDto | null>(null);
const theme = ref<ThemeId>(DEFAULT_THEME);
const selectedTaskId = ref<string | null>(null);
const addMode = ref<"magnet" | "torrent" | null>(null);
const settingsOpen = ref(false);
const events = ref<LogEntry[]>([]);
const busy = ref(false);

type TaskFilter = "all" | "active" | "done" | "paused";

const filterOptions: Array<{ id: TaskFilter; label: string }> = [
  { id: "all", label: "Wszystkie" },
  { id: "active", label: "Aktywne" },
  { id: "done", label: "Ukończone" },
  { id: "paused", label: "Wstrzymane" },
];
const filter = ref<TaskFilter>("all");
const query = ref("");
const limitDown = ref("0");
const limitUp = ref("0");

let logId = 0;
let refreshTimer: number | undefined;
let pollTimer: number | undefined;
let refreshing = false;
let disposers: Array<() => void> = [];

const selectedTask = computed(
  () => tasks.value.find((task) => task.taskId === selectedTaskId.value) ?? null,
);

function isPausedTask(task: TaskDto): boolean {
  return task.paused || task.state.type === "paused";
}

function isActiveTask(task: TaskDto): boolean {
  return (
    !task.paused &&
    ["downloading", "fetchingMetadata", "checkingFiles", "checkingResumeData"].includes(
      task.state.type,
    )
  );
}

function isDoneTask(task: TaskDto): boolean {
  return task.state.type === "finished" || task.state.type === "seeding";
}

const activeCount = computed(() => tasks.value.filter(isActiveTask).length);

/** Counts always describe the whole list, never the filtered view. */
const counts = computed(() => ({
  all: tasks.value.length,
  active: activeCount.value,
  done: tasks.value.filter(isDoneTask).length,
  paused: tasks.value.filter(isPausedTask).length,
}));

const visibleTasks = computed(() => {
  const needle = query.value.trim().toLowerCase();
  return tasks.value.filter((task) => {
    if (filter.value === "active" && !isActiveTask(task)) return false;
    if (filter.value === "done" && !isDoneTask(task)) return false;
    if (filter.value === "paused" && !isPausedTask(task)) return false;
    if (!needle) return true;
    return (
      taskTitle(task).toLowerCase().includes(needle) ||
      task.taskId.toLowerCase().includes(needle)
    );
  });
});

const totalDownRate = computed(() =>
  tasks.value.reduce((sum, task) => sum + task.downloadRate, 0),
);
const totalUpRate = computed(() => tasks.value.reduce((sum, task) => sum + task.uploadRate, 0));

const downloadDirLabel = computed(() => {
  const path = settings.value?.downloadDir ?? "";
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
});

/** `cancel_add` only has something to abort while the metadata is missing. */
const metadataMissing = computed(
  () => selectedTask.value !== null && selectedTask.value.files.length === 0,
);

/**
 * One button for pause and resume: it always names the action it will take, so
 * neither state leaves a dead button that looks usable.
 */
const canResume = computed(() => selectedTask.value?.paused === true);
const canPause = computed(() => {
  const task = selectedTask.value;
  if (!task || task.paused) return false;
  return !["notRunning", "error", "unknown"].includes(task.state.type);
});
const toggleEnabled = computed(() => canPause.value || canResume.value);
const toggleLabel = computed(() => (canResume.value ? "Wznów" : "Wstrzymaj"));
const addMenuOpen = ref(false);

function toggleTask(): void {
  if (canResume.value) void runTaskAction("resume");
  else if (canPause.value) void runTaskAction("pause");
}

function pushLog(text: string, bad = false): void {
  logId += 1;
  events.value = [{ id: logId, text, bad }, ...events.value].slice(0, 200);
}

function applySnapshot(value: SnapshotDto): void {
  tasks.value = value.tasks;
  sequence.value = value.sequence;
  limits.value = value.limits;
}

async function refresh(): Promise<void> {
  refreshing = true;
  try {
    applySnapshot(await snapshot());
  } finally {
    refreshing = false;
  }
}

/**
 * The event stream reports changes, not progress: bytes arrive without an
 * event, so an active task needs a poll or the percentage only moves when a
 * command happens to refresh it. Idle tasks are not polled.
 */
async function pollProgress(): Promise<void> {
  if (refreshing || !available || activeCount.value === 0) return;
  try {
    await refresh();
  } catch (error) {
    pushLog(`snapshot: ${describeError(error)}`, true);
  }
}

function scheduleRefresh(): void {
  if (refreshTimer !== undefined) return;
  refreshTimer = window.setTimeout(() => {
    refreshTimer = undefined;
    refresh()
      .catch((error: unknown) => pushLog(`snapshot: ${describeError(error)}`, true));
  }, 150);
}

async function run(label: string, action: () => Promise<unknown>): Promise<void> {
  busy.value = true;
  try {
    await action();
  } catch (error) {
    pushLog(`${label}: ${describeError(error)}`, true);
  } finally {
    busy.value = false;
  }
}

async function addTask(payload: {
  mode: "magnet" | "torrent";
  value: string;
  bytes?: number[];
  name?: string;
}): Promise<void> {
  await run("add", async () => {
    const args =
      payload.mode === "magnet"
        ? { magnet: payload.value }
        : payload.bytes
          ? { torrentBytes: payload.bytes, torrentName: payload.name }
          : { torrentPath: payload.value };
    const outcome = await invoke<AddOutcomeDto>("add", args);
    addMode.value = null;
    pushLog(
      `dodano ${outcome.taskId.slice(0, 12)}${outcome.isDuplicate ? " (duplikat)" : ""}`,
    );
    await refresh();
    selectedTaskId.value = outcome.taskId;
  });
}

async function runTaskAction(action: "pause" | "resume"): Promise<void> {
  const task = selectedTask.value;
  if (!task) return;
  await run(action, async () => {
    await invoke(action, { taskId: task.taskId });
    await refresh();
  });
}

async function cancelSelected(): Promise<void> {
  const task = selectedTask.value;
  if (!task) return;
  await run("cancel_add", async () => {
    await invoke("cancel_add", { taskId: task.taskId });
    await refresh();
  });
}

async function removeSelected(deleteData: boolean): Promise<void> {
  const task = selectedTask.value;
  if (!task) return;
  if (deleteData && !window.confirm("Usunąć zadanie razem z pobranymi danymi?")) return;
  await run("remove", async () => {
    await invoke("remove", { taskId: task.taskId, deleteData });
    await refresh();
  });
}

async function applySelection(selected: number[]): Promise<void> {
  const task = selectedTask.value;
  if (!task) return;
  await run("set_selection", async () => {
    await invoke("set_selection", { taskId: task.taskId, selected });
    await refresh();
  });
}

async function applyLimits(next: { downloadBps: number; uploadBps: number }): Promise<void> {
  await run("set_session_limits", async () => {
    limits.value = await invoke<LimitsDto>("set_session_limits", next);
    if (settings.value) {
      settings.value = {
        ...settings.value,
        limits: {
          downloadBytesPerSec: limits.value.downloadBps,
          uploadBytesPerSec: limits.value.uploadBps,
        },
      };
    }
  });
}

function applyBarLimits(): void {
  const toBps = (raw: string): number => {
    const kib = Number(raw);
    return Number.isFinite(kib) && kib > 0 ? Math.round(kib * 1024) : 0;
  };
  void applyLimits({
    downloadBps: toBps(limitDown.value),
    uploadBps: toBps(limitUp.value),
  });
}

// The inputs follow the session, so a limit changed in the settings panel is
// visible in the bar without reopening anything.
watch(
  limits,
  (value) => {
    limitDown.value = String(Math.round(value.downloadBps / 1024));
    limitUp.value = String(Math.round(value.uploadBps / 1024));
  },
  { immediate: true },
);

async function saveDownloadDir(path: string): Promise<void> {
  await run("set_download_dir", async () => {
    settings.value = await invoke<SettingsDto>("set_download_dir", { path });
    pushLog(`katalog pobierania: ${settings.value.downloadDir}`);
  });
}

/** Starts a native resize from the edge of the frameless window. */
function startResize(direction: ResizeDirection): void {
  if (!available) return;
  currentWindow()
    .startResizeDragging(direction)
    .catch((error: unknown) => pushLog(`okno: ${describeError(error)}`, true));
}

/** The palette changes first, so the switch is immediate; a rejected save puts it back. */
async function chooseTheme(id: string): Promise<void> {
  const previous = theme.value;
  theme.value = applyTheme(id);
  cacheTheme(theme.value);
  if (!available) return;
  try {
    settings.value = await invoke<SettingsDto>("set_theme", { theme: theme.value });
    pushLog(`motyw: ${theme.value}`);
  } catch (error) {
    theme.value = applyTheme(previous);
    cacheTheme(previous);
    pushLog(`motyw: ${describeError(error)}`, true);
  }
}

function onEngineEvent(envelope: EventEnvelope): void {
  const kind = envelope.kind;
  const task = "taskId" in kind ? ` ${kind.taskId.slice(0, 12)}` : "";
  let extra = "";
  if (kind.type === "taskError") extra = ` — ${kind.message}`;
  if (kind.type === "pauseChanged") extra = kind.paused ? " (wstrzymane)" : " (wznowione)";
  pushLog(
    `#${envelope.sequence} ${kind.type}${task}${extra}`,
    kind.type === "taskError",
  );
  scheduleRefresh();
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key !== "Escape") return;
  if (addMode.value) addMode.value = null;
  else if (addMenuOpen.value) addMenuOpen.value = false;
  else if (settingsOpen.value) settingsOpen.value = false;
}

watch(visibleTasks, (value) => {
  if (selectedTaskId.value && value.some((task) => task.taskId === selectedTaskId.value)) return;
  selectedTaskId.value = value[0]?.taskId ?? null;
});

onMounted(async () => {
  theme.value = cachedTheme();
  window.addEventListener("keydown", onKeydown);
  if (!available) return;
  pollTimer = window.setInterval(pollProgress, 1000);
  await run("start", async () => {
    disposers = await subscribe(applySnapshot, onEngineEvent);
    settings.value = await invoke<SettingsDto>("settings");
    theme.value = applyTheme(settings.value.theme);
    cacheTheme(theme.value);
    const diagnostics = await invoke<DiagnosticsDto>("diagnostics");
    for (const warning of diagnostics.warnings) pushLog(`start: ${warning}`, true);
    await refresh();
  });
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  if (refreshTimer !== undefined) window.clearTimeout(refreshTimer);
  if (pollTimer !== undefined) window.clearInterval(pollTimer);
  for (const dispose of disposers) dispose();
});
</script>

<template>
  <div class="app">
    <TitleBar />
    <header class="toolbar">
      <div class="tools" role="toolbar" aria-label="Zadania">
        <div class="add-menu">
          <button
            type="button"
            class="primary"
            :disabled="!available || busy"
            :aria-expanded="addMenuOpen"
            @click="addMenuOpen = !addMenuOpen"
          >
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 3v10M3 8h10" /></svg>
            Dodaj
            <span class="caret" aria-hidden="true">▾</span>
          </button>
          <div v-if="addMenuOpen" class="menu" role="menu">
            <button
              type="button"
              role="menuitem"
              @click="
                addMenuOpen = false;
                addMode = 'magnet';
              "
            >
              Magnet…
            </button>
            <button
              type="button"
              role="menuitem"
              @click="
                addMenuOpen = false;
                addMode = 'torrent';
              "
            >
              Plik .torrent…
            </button>
          </div>
        </div>
        <span class="sep" aria-hidden="true"></span>
        <button
          type="button"
          :disabled="!toggleEnabled || busy"
          :title="canResume ? 'Wznów zaznaczone zadanie' : 'Wstrzymaj zaznaczone zadanie'"
          @click="toggleTask"
        >
          <svg v-if="canResume" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M5 3l8 5-8 5z" />
          </svg>
          <svg v-else viewBox="0 0 16 16" aria-hidden="true">
            <path d="M6 4v8M10 4v8" />
          </svg>
          {{ toggleLabel }}
        </button>
        <button
          type="button"
          :disabled="!selectedTask || busy || !metadataMissing"
          @click="cancelSelected"
        >
          Anuluj dodawanie
        </button>
        <span class="sep" aria-hidden="true"></span>
        <button type="button" :disabled="!selectedTask || busy" @click="removeSelected(false)">
          Usuń
        </button>
        <button
          type="button"
          class="icon"
          :disabled="!selectedTask || busy"
          title="Usuń razem z danymi"
          aria-label="Usuń razem z danymi"
          @click="removeSelected(true)"
        >
          <svg viewBox="0 0 16 16" aria-hidden="true">
            <path d="M3 5h10M6 5V3h4v2M5 5l1 8h4l1-8" />
          </svg>
        </button>
        <span class="spacer"></span>
        <button
          type="button"
          class="icon"
          :disabled="!available || busy || !settings"
          title="Ustawienia"
          aria-label="Ustawienia"
          @click="settingsOpen = true"
        >
          <svg viewBox="0 0 16 16" aria-hidden="true">
            <circle cx="8" cy="8" r="2.4" />
            <path d="M8 2v2M8 12v2M2 8h2M12 8h2M3.8 3.8l1.4 1.4M10.8 10.8l1.4 1.4M12.2 3.8l-1.4 1.4M5.2 10.8l-1.4 1.4" />
          </svg>
        </button>
      </div>
    </header>

    <section class="taskbar" aria-label="Filtry i limity">
      <div class="filters" role="group" aria-label="Filtr zadań">
        <button
          v-for="entry in filterOptions"
          :key="entry.id"
          type="button"
          :class="{ on: filter === entry.id }"
          :aria-pressed="filter === entry.id"
          @click="filter = entry.id"
        >
          {{ entry.label }} <span class="count">{{ counts[entry.id] }}</span>
        </button>
      </div>
      <input
        v-model="query"
        class="search"
        type="search"
        placeholder="Szukaj zadań…"
        aria-label="Szukaj zadań"
      />
      <div class="bar-limits" title="Globalny limit sesji; 0 oznacza brak limitu">
        <label>
          ↓
          <input
            v-model="limitDown"
            type="number"
            min="0"
            step="16"
            aria-label="Limit pobierania w KiB/s"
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
            aria-label="Limit wysyłania w KiB/s"
          />
          KiB/s
        </label>
        <button type="button" :disabled="!available || busy" @click="applyBarLimits">
          Zastosuj
        </button>
      </div>
      <button
        type="button"
        class="dir"
        :disabled="!settings"
        :title="settings?.downloadDir ?? ''"
        @click="settingsOpen = true"
      >
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2 4h5l1.5 2H14v7H2z" /></svg>
        {{ downloadDirLabel || "Katalog" }}
      </button>
    </section>

    <p v-if="!available" class="notice">
      Ten widok wymaga okna ANOVA (brak window.__TAURI__).
    </p>
    <TaskTable
      v-else
      :tasks="visibleTasks"
      :total="tasks.length"
      :selected="selectedTaskId"
      @select="selectedTaskId = $event"
    />

    <BottomPanel
      v-if="available"
      :task="selectedTask"
      :events="events"
      @selection="applySelection"
    />

    <footer class="statusbar">
      <span>Zadania: {{ tasks.length }}</span>
      <span v-if="visibleTasks.length !== tasks.length">Widoczne: {{ visibleTasks.length }}</span>
      <span>Aktywne: {{ activeCount }}</span>
      <span>↓ {{ formatSpeed(totalDownRate) }} · ↑ {{ formatSpeed(totalUpRate) }}</span>
      <span>Limit pobierania: {{ formatRate(limits.downloadBps) }}</span>
      <span>Limit wysyłania: {{ formatRate(limits.uploadBps) }}</span>
      <span class="right">sekwencja {{ sequence }}</span>
    </footer>

    <div class="resize n" @mousedown.prevent="startResize('North')"></div>
    <div class="resize s" @mousedown.prevent="startResize('South')"></div>
    <div class="resize w" @mousedown.prevent="startResize('West')"></div>
    <div class="resize e" @mousedown.prevent="startResize('East')"></div>
    <div class="resize nw" @mousedown.prevent="startResize('NorthWest')"></div>
    <div class="resize ne" @mousedown.prevent="startResize('NorthEast')"></div>
    <div class="resize sw" @mousedown.prevent="startResize('SouthWest')"></div>
    <div class="resize se" @mousedown.prevent="startResize('SouthEast')"></div>

    <AddPanel
      v-if="addMode"
      :mode="addMode ?? 'magnet'"
      :download-dir="settings?.downloadDir ?? ''"
      @close="addMode = null"
      @submit="addTask"
    />

    <SettingsPanel
      v-if="settingsOpen && settings"
      :settings="settings"
      :theme="theme"
      @close="settingsOpen = false"
      @theme="chooseTheme"
      @limits="applyLimits"
      @download-dir="saveDownloadDir"
    />
  </div>
</template>
