<script setup lang="ts">
import { t } from "./i18n";
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import AddPanel from "./components/AddPanel.vue";
import BottomPanel from "./components/BottomPanel.vue";
import SettingsPanel from "./components/SettingsPanel.vue";
import TaskTable from "./components/TaskTable.vue";
import TitleBar from "./components/TitleBar.vue";
import TrackerEditor from "./components/TrackerEditor.vue";
import { describeError, formatSpeed, taskTitle } from "./format";
import {
  countTasks,
  filterTasks,
  isActiveTask,
  kibInputToBps,
  totalRates,
  type TaskFilter,
} from "./task-filter";
import { currentWindow, hasTauri, invoke, isMockPreview, snapshot, subscribe, type ResizeDirection } from "./ipc";
import { SelectionSync, withTaskSelection } from "./selection-sync";
import {
  clickSelection,
  emptySelection,
  marqueeSelection,
  pruneSelection,
  selectOnly,
  taskCountLabel,
  type SelectionState,
} from "./task-selection";
import { applyTheme, cacheTheme, cachedTheme, DEFAULT_THEME, type ThemeId } from "./theme";
import {
  fetchNewerVersion,
  fetchReleaseNotes,
  renderMarkdownLite,
  shouldShowChangelog,
} from "./update";
import { version as appVersion } from "../package.json";
import type {
  ActivityEventDto,
  AddOutcomeDto,
  DiagnosticsDto,
  EventEnvelope,
  LimitsDto,
  LogEntry,
  SettingsDto,
  SnapshotDto,
  TaskDto,
  TrackerDto,
} from "./types";

const available = hasTauri() || isMockPreview();

const tasks = ref<TaskDto[]>([]);
const sequence = ref(0);
const limits = ref<LimitsDto>({ downloadBps: 0, uploadBps: 0 });
const settings = ref<SettingsDto | null>(null);
const newerVersion = ref<string | null>(null);
/** Set after an update until the changelog banner/dialog is closed. */
const updatedToVersion = ref<string | null>(null);
const changelogOpen = ref(false);
const changelogNotes = ref<string | null>(null);
const changelogLoading = ref(false);
const theme = ref<ThemeId>(DEFAULT_THEME);
const selection = ref<SelectionState>(emptySelection());
const addMode = ref<"magnet" | "torrent" | null>(null);
const torrentFileInput = ref<HTMLInputElement | null>(null);
const initialTorrentFile = ref<{ name: string; bytes: number[] } | null>(null);

async function onTorrentFilePicked(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = "";
  if (!file) return;
  const bytes = new Uint8Array(await file.arrayBuffer());
  initialTorrentFile.value = { name: file.name, bytes: Array.from(bytes) };
  addMode.value = "torrent";
}
const settingsOpen = ref(false);
const events = ref<LogEntry[]>([]);
/** Merged activity entries from the engine snapshot. */
const activity = ref<ActivityEventDto[]>([]);
/** Engine activity plus this window's own log lines, as one list. */
const activityEntries = computed<ActivityEventDto[]>(() => [
  ...activity.value,
  ...events.value.map((entry) => ({
    id: -entry.id,
    taskId: null,
    category: entry.bad ? ("error" as const) : ("task" as const),
    level: entry.bad ? ("error" as const) : ("info" as const),
    message: entry.text,
    count: 1,
    firstAt: entry.at,
    lastAt: entry.at,
  })),
]);
const busy = ref(false);
const removeOpen = ref(false);
const removeDeleteData = ref(false);
const removeTargets = ref<TaskDto[]>([]);
const trackerTask = ref<TaskDto | null>(null);
const contextMenu = ref<{ taskId: string; x: number; y: number } | null>(null);
const moveTask = ref<TaskDto | null>(null);
const moveDir = ref("");
/** false: move the data; true: point at data already there and recheck. */
const moveRelocate = ref(false);

const BOTTOM_HEIGHT_KEY = "anova.bottom-height";
const MIN_BOTTOM_HEIGHT = 120;
const bottomHeight = ref(264);
try {
  const stored = Number(window.localStorage.getItem(BOTTOM_HEIGHT_KEY));
  if (Number.isFinite(stored) && stored >= MIN_BOTTOM_HEIGHT) bottomHeight.value = stored;
} catch {
  // The default height holds when the cache is unavailable.
}

const filterOptions: Array<{ id: TaskFilter; label: string }> = [
  { id: "all", label: t("Wszystkie") },
  { id: "active", label: t("Aktywne") },
  { id: "done", label: t("Ukończone") },
  { id: "paused", label: t("Wstrzymane") },
];
const filter = ref<TaskFilter>("all");
const categoryFilter = ref<string | null>(null);
const query = ref("");
const limitDown = ref("0");
const limitUp = ref("0");
// A field the user is editing must not be overwritten by the next snapshot:
// snapshots arrive every second and would reset the input mid-typing.
const limitDownDirty = ref(false);
const limitUpDirty = ref(false);

let logId = 0;
let refreshTimer: number | undefined;
let pollTimer: number | undefined;
let refreshing = false;
let disposers: Array<() => void> = [];

const selectedTask = computed(
  () => tasks.value.find((task) => task.taskId === selection.value.active) ?? null,
);
const selectedTasks = computed(() =>
  tasks.value.filter((task) => selection.value.ids.includes(task.taskId)),
);

const activeCount = computed(() => tasks.value.filter(isActiveTask).length);

/** Counts always describe the whole list, never the filtered view. */
const counts = computed(() => countTasks(tasks.value));

const visibleTasks = computed(() =>
  filterTasks(tasks.value, filter.value, query.value).filter(
    (task) => !categoryFilter.value || task.category === categoryFilter.value,
  ),
);
const categoryCounts = computed(() => {
  const map = new Map<string, number>();
  for (const task of tasks.value) {
    if (task.category) map.set(task.category, (map.get(task.category) ?? 0) + 1);
  }
  return map;
});

const totalDownRate = computed(() => totalRates(tasks.value).download);
const totalUpRate = computed(() => totalRates(tasks.value).upload);

/** `cancel_add` only has something to abort while the metadata is missing. */
const metadataMissing = computed(
  () => selectedTask.value !== null && selectedTask.value.files.length === 0,
);

/**
 * One button for pause and resume: it always names the action it will take, so
 * neither state leaves a dead button that looks usable.
 */
const canResume = computed(
  () =>
    selectedTasks.value.length > 0 &&
    selectedTasks.value.every((task) => task.paused && !task.movingTo),
);
const canPause = computed(() =>
  selectedTasks.value.some(
    (task) =>
      !task.paused &&
      !task.movingTo &&
      !["notRunning", "error", "unknown"].includes(task.state.type),
  ),
);
const toggleEnabled = computed(() => canPause.value || canResume.value);
const toggleLabel = computed(() => (canResume.value ? t("Wznów") : t("Wstrzymaj")));
const canRecheck = computed(() => {
  const task = selectedTask.value;
  if (!task || task.files.length === 0 || task.movingTo) return false;
  return !["notRunning", "checkingFiles", "checkingResumeData"].includes(task.state.type);
});
const canReannounce = computed(() => {
  const task = selectedTask.value;
  if (!task || task.trackers.length === 0 || task.movingTo) return false;
  return !["notRunning", "checkingFiles", "checkingResumeData"].includes(task.state.type);
});
const canMove = computed(() => {
  const task = selectedTask.value;
  return Boolean(task && task.files.length > 0 && !task.movingTo);
});
const addMenuOpen = ref(false);

function toggleTask(): void {
  if (canResume.value) void runTaskAction("resume");
  else if (canPause.value) void runTaskAction("pause");
}

function pushLog(text: string, bad = false): void {
  logId += 1;
  const at = Math.floor(Date.now() / 1000);
  events.value = [{ id: logId, text, bad, at }, ...events.value].slice(0, 200);
}

const selectionSync = new SelectionSync({
  send: (taskId, selected) => invoke("set_selection", { taskId, selected }),
  refresh,
  onError: (taskId, error) => {
    pushLog(`set_selection ${taskId.slice(0, 12)}: ${describeError(error)}`, true);
    refresh().catch((refreshError: unknown) =>
      pushLog(`snapshot: ${describeError(refreshError)}`, true),
    );
  },
});

function applySnapshot(value: SnapshotDto): void {
  // Snapshots carry files only for the selected task; keep the last
  // known list of the others so titles and counts do not flicker.
  const previous = new Map(tasks.value.map((task) => [task.taskId, task]));
  const merged = value.tasks.map((task) => {
    const old = previous.get(task.taskId);
    return task.files.length === 0 && old && old.files.length > 0
      ? { ...task, files: old.files, name: task.name ?? old.name }
      : task;
  });
  // A poll can answer with a snapshot taken before the last set_selection.
  // Keep the user's newer choice visible until the engine catches up.
  tasks.value = selectionSync.overlay(merged);
  sequence.value = value.sequence;
  limits.value = value.limits;
  activity.value = value.activity ?? [];
}

// Files arrive only for the selected task, so a selection change
// needs a fresh snapshot even when nothing is transferring.
watch(
  () => selection.value.active,
  (active, previous) => {
    if (active && active !== previous) scheduleRefresh();
  },
);

async function refresh(): Promise<void> {
  refreshing = true;
  try {
    applySnapshot(await snapshot(selection.value.active));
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
  const moving = tasks.value.some((task) => task.movingTo);
  if (refreshing || !available || (activeCount.value === 0 && !moving)) return;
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

/** The dialog commits its own preview; the window only reports and selects. */
function onAdded(outcome: AddOutcomeDto): void {
  addMode.value = null;
  pushLog(`${t("dodano")} ${outcome.taskId.slice(0, 12)}${outcome.isDuplicate ? ` (${t("duplikat")})` : ""}`);
  selection.value = selectOnly(outcome.taskId);
  scheduleRefresh();
}

function onAlreadyAdded(taskId: string): void {
  addMode.value = null;
  pushLog(`${t("już dodane")} ${taskId.slice(0, 12)}`);
  selection.value = selectOnly(taskId);
  scheduleRefresh();
}

async function runTaskAction(action: "pause" | "resume"): Promise<void> {
  const targets = selectedTasks.value.filter((task) =>
    action === "resume"
      ? task.paused
      : !task.paused && !["notRunning", "error", "unknown"].includes(task.state.type),
  );
  if (targets.length === 0) return;
  await run(action, async () => {
    for (const task of targets) {
      await invoke(action, { taskId: task.taskId });
    }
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

function requestRemove(): void {
  if (selectedTasks.value.length === 0) return;
  if (selectedTasks.value.some((task) => task.movingTo)) {
    pushLog(t("usuń: zadanie jest w trakcie przenoszenia"), true);
    return;
  }
  removeTargets.value = [...selectedTasks.value];
  removeDeleteData.value = false;
  removeOpen.value = true;
}

function closeRemove(): void {
  removeOpen.value = false;
  removeTargets.value = [];
}

async function confirmRemove(): Promise<void> {
  const targets = removeTargets.value;
  if (targets.length === 0) return;
  const deleteData = removeDeleteData.value;
  closeRemove();
  await run("remove", async () => {
    for (const task of targets) {
      await invoke("remove", { taskId: task.taskId, deleteData });
    }
    selection.value = emptySelection();
    await refresh();
  });
}

function onRowClick(
  taskId: string,
  orderedIds: string[],
  modifiers: { ctrl: boolean; shift: boolean },
): void {
  selection.value = clickSelection(selection.value, orderedIds, taskId, modifiers);
}

function onMarquee(hitIds: string[], base: SelectionState, additive: boolean): void {
  selection.value = marqueeSelection(base, hitIds, additive);
}

function applySelection(selected: number[]): void {
  const task = selectedTask.value;
  if (!task) return;
  // The checkbox answers immediately; the queued command and the following
  // snapshot only confirm what is already on screen.
  tasks.value = withTaskSelection(tasks.value, task.taskId, selected);
  selectionSync.request(task.taskId, selected);
}

async function applyPriority(indices: number[], priority: number): Promise<void> {
  const task = selectedTask.value;
  if (!task || indices.length === 0) return;
  await run("set_file_priorities", async () => {
    await invoke("set_file_priorities", {
      taskId: task.taskId,
      priorities: indices.map((index) => [index, priority]),
    });
    await refresh();
  });
}

const EXECUTABLE_EXTENSIONS = [
  "exe", "msi", "bat", "cmd", "ps1", "com", "scr", "vbs", "js", "jar", "dll",
];

async function openFile(
  path: string,
  reveal: boolean,
  downloaded: number,
  size: number,
): Promise<void> {
  const task = selectedTask.value;
  if (!task) return;
  const extension = path.split(".").pop()?.toLowerCase() ?? "";
  const incomplete = size > 0 && downloaded < size;
  if (!reveal && incomplete && EXECUTABLE_EXTENSIONS.includes(extension)) {
    const percent = Math.round((downloaded / size) * 100);
    if (
      !window.confirm(
        `${t("Ten plik wykonywalny jest pobrany w")} ${percent}%. ${t("Uruchomienie niekompletnego pliku może się nie udać albo zachować nieprzewidywalnie. Otworzyć mimo to?")}`,
      )
    ) {
      return;
    }
  }
  const full = `${task.savePath.replace(/[\\/]+$/, "")}\\${path.replace(/\//g, "\\")}`;
  await run("open_path", async () => {
    await invoke("open_path", { path: full, reveal });
  });
}

async function applyTaskLimits(next: LimitsDto): Promise<void> {
  const task = selectedTask.value;
  if (!task) return;
  await run("set_torrent_limits", async () => {
    await invoke("set_torrent_limits", {
      taskId: task.taskId,
      downloadBps: next.downloadBps,
      uploadBps: next.uploadBps,
    });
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
  const next = {
    downloadBps: kibInputToBps(limitDown.value),
    uploadBps: kibInputToBps(limitUp.value),
  };
  limitDownDirty.value = false;
  limitUpDirty.value = false;
  void applyLimits(next);
}

// The inputs follow the session, so a limit changed in the settings panel is
// visible in the bar without reopening anything.
watch(
  limits,
  (value) => {
    if (!limitDownDirty.value) {
      limitDown.value = String(Math.round(value.downloadBps / 1024));
    }
    if (!limitUpDirty.value) {
      limitUp.value = String(Math.round(value.uploadBps / 1024));
    }
  },
  { immediate: true },
);

async function saveCategories(categories: SettingsDto["categories"]): Promise<void> {
  await run("set_categories", async () => {
    settings.value = await invoke<SettingsDto>("set_categories", { categories });
  });
}

async function saveCloseToTray(enabled: boolean): Promise<void> {
  await run("set_close_to_tray", async () => {
    settings.value = await invoke<SettingsDto>("set_close_to_tray", { enabled });
  });
}

async function saveCheckUpdates(enabled: boolean): Promise<void> {
  await run("set_check_updates", async () => {
    settings.value = await invoke<SettingsDto>("set_check_updates", { enabled });
  });
}

/** The Settings panel already saved it through the shell; keep the
    local copy in step so reopening shows the same path. */
function noteIpfilterPath(path: string | null): void {
  if (settings.value) settings.value = { ...settings.value, ipfilterPath: path };
}

function openReleasePage(): void {
  if (!newerVersion.value) return;
  void invoke("open_release_page", { version: newerVersion.value }).catch(
    (error: unknown) => pushLog(`update: ${describeError(error)}`, true),
  );
}

/** Records the running version as seen; the banner never returns for it. */
function markVersionSeen(): void {
  updatedToVersion.value = null;
  changelogOpen.value = false;
  void invoke<SettingsDto>("set_last_seen_version", { version: appVersion })
    .then((saved) => {
      settings.value = saved;
    })
    .catch((error: unknown) => pushLog(`update: ${describeError(error)}`, true));
}

async function openChangelog(): Promise<void> {
  changelogOpen.value = true;
  changelogNotes.value = null;
  changelogLoading.value = true;
  changelogNotes.value = await fetchReleaseNotes(appVersion);
  changelogLoading.value = false;
}

/** Links in the notes open in the browser, never inside the app window. */
function onChangelogClick(event: MouseEvent): void {
  const anchor = (event.target as HTMLElement).closest("a[data-external]");
  if (!anchor) return;
  event.preventDefault();
  const url = anchor.getAttribute("data-external");
  if (!url) return;
  void invoke("open_external_url", { url }).catch((error: unknown) =>
    pushLog(`update: ${describeError(error)}`, true),
  );
}

function openCurrentReleasePage(): void {
  void invoke("open_release_page", { version: appVersion }).catch(
    (error: unknown) => pushLog(`update: ${describeError(error)}`, true),
  );
}

async function saveDownloadDir(path: string): Promise<void> {
  await run("set_download_dir", async () => {
    settings.value = await invoke<SettingsDto>("set_download_dir", { path });
    pushLog(`${t("katalog pobierania")}: ${settings.value.downloadDir}`);
  });
}

/** Starts a native resize from the edge of the frameless window. */
function startResize(direction: ResizeDirection): void {
  if (!hasTauri()) return;
  currentWindow()
    .startResizeDragging(direction)
    .catch((error: unknown) => pushLog(`okno: ${describeError(error)}`, true));
}

function clampBottomHeight(value: number): number {
  const maximum = Math.max(MIN_BOTTOM_HEIGHT, window.innerHeight - 220);
  return Math.min(maximum, Math.max(MIN_BOTTOM_HEIGHT, Math.round(value)));
}

/** The splitter above the details panel works like a classic window divider. */
function startPanelResize(event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  const handle = event.currentTarget as HTMLElement;
  const startY = event.clientY;
  const startHeight = bottomHeight.value;
  handle.setPointerCapture(event.pointerId);
  document.body.classList.add("panel-resize");

  const move = (moveEvent: PointerEvent): void => {
    if (moveEvent.pointerId !== event.pointerId) return;
    bottomHeight.value = clampBottomHeight(startHeight - (moveEvent.clientY - startY));
  };
  const finish = (): void => {
    handle.removeEventListener("pointermove", move);
    handle.removeEventListener("pointerup", finish);
    handle.removeEventListener("pointercancel", finish);
    document.body.classList.remove("panel-resize");
    try {
      window.localStorage.setItem(BOTTOM_HEIGHT_KEY, String(bottomHeight.value));
    } catch {
      // The height still holds for this session.
    }
  };

  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", finish);
  handle.addEventListener("pointercancel", finish);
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
  // Tracker statuses arrive in bursts (one per announce); the Trackers tab
  // shows them, the activity log would drown in them.
  if (kind.type === "trackerStatusChanged") {
    scheduleRefresh();
    return;
  }
  // The activity log carries the readable version of these events;
  // raw sequence lines would only duplicate it.
  scheduleRefresh();
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === "Delete") {
    const target = event.target as HTMLElement | null;
    const editing =
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLSelectElement ||
      target?.isContentEditable === true;
    const dialogOpen =
      removeOpen.value ||
      moveTask.value !== null ||
      addMode.value !== null ||
      settingsOpen.value ||
      trackerTask.value !== null;
    if (!editing && !dialogOpen && !contextMenu.value && !addMenuOpen.value && !busy.value) {
      event.preventDefault();
      requestRemove();
    }
    return;
  }
  if (event.key !== "Escape") return;
  if (contextMenu.value) closeContextMenu();
  else if (moveTask.value) closeMove();
  else if (removeOpen.value) closeRemove();
  else if (addMode.value) addMode.value = null;
  else if (addMenuOpen.value) addMenuOpen.value = false;
  else if (settingsOpen.value) settingsOpen.value = false;
}

function openTaskMenu(taskId: string, x: number, y: number): void {
  // Right-clicking inside the selection keeps it; outside, it selects first.
  if (!selection.value.ids.includes(taskId)) {
    selection.value = selectOnly(taskId);
  } else {
    selection.value = { ...selection.value, active: taskId };
  }
  contextMenu.value = {
    taskId,
    x: Math.max(4, Math.min(x, window.innerWidth - 240)),
    y: Math.max(4, Math.min(y, window.innerHeight - 290)),
  };
}

function closeContextMenu(): void {
  contextMenu.value = null;
}

function openTrackerEditor(task: TaskDto | null): void {
  if (!task) return;
  contextMenu.value = null;
  trackerTask.value = task;
}

function editTrackersFromMenu(): void {
  const menu = contextMenu.value;
  if (!menu) return;
  const task = tasks.value.find((entry) => entry.taskId === menu.taskId) ?? null;
  openTrackerEditor(task);
}

function toggleFromMenu(): void {
  closeContextMenu();
  toggleTask();
}

function removeFromMenu(): void {
  closeContextMenu();
  requestRemove();
}

async function recheckFromMenu(): Promise<void> {
  const menu = contextMenu.value;
  if (!menu) return;
  closeContextMenu();
  await run("recheck", async () => {
    await invoke("recheck", { taskId: menu.taskId });
    await refresh();
  });
}

async function reannounceFromMenu(): Promise<void> {
  const menu = contextMenu.value;
  if (!menu) return;
  closeContextMenu();
  await run("reannounce", async () => {
    await invoke("reannounce", { taskId: menu.taskId });
    await refresh();
  });
}

async function openTaskFolder(taskId: string): Promise<void> {
  await run("open_task_folder", async () => {
    await invoke("open_task_folder", { taskId });
  });
}

async function toggleSequentialFromMenu(): Promise<void> {
  const task = selectedTask.value;
  closeContextMenu();
  if (!task) return;
  await invoke("set_sequential", { taskId: task.taskId, sequential: !task.sequential }).catch(
    () => {},
  );
  await refresh();
}

async function setCategoryFromMenu(category: string | null): Promise<void> {
  const task = selectedTask.value;
  closeContextMenu();
  if (!task) return;
  await invoke("set_category", { taskId: task.taskId, category }).catch(() => {});
  await refresh();
}

async function newCategoryFromMenu(): Promise<void> {
  const name = window.prompt(t("Nazwa nowej kategorii:"))?.trim();
  if (!name || !settings.value) return;
  if (!settings.value.categories.some((entry) => entry.name === name)) {
    settings.value = await invoke<SettingsDto>("set_categories", {
      categories: [...settings.value.categories, { name, dir: "" }],
    }).catch(() => settings.value);
  }
  await setCategoryFromMenu(name);
}

async function openFolderFromMenu(): Promise<void> {
  const menu = contextMenu.value;
  if (!menu) return;
  closeContextMenu();
  await run("open_task_folder", async () => {
    await invoke("open_task_folder", { taskId: menu.taskId });
  });
}

function moveFromMenu(relocate = false): void {
  const menu = contextMenu.value;
  if (!menu) return;
  const task = tasks.value.find((entry) => entry.taskId === menu.taskId) ?? null;
  closeContextMenu();
  if (!task || task.movingTo) return;
  moveTask.value = task;
  moveDir.value = task.savePath;
  moveRelocate.value = relocate;
}

async function browseMoveDir(): Promise<void> {
  const picked = await invoke<string | null>("pick_directory", {
    start: moveDir.value || moveTask.value?.savePath || null,
  }).catch((error: unknown) => {
    pushLog(`${t("wybór katalogu")}: ${describeError(error)}`, true);
    return null;
  });
  if (picked) moveDir.value = picked;
}

function closeMove(): void {
  moveTask.value = null;
  moveDir.value = "";
}

async function confirmMove(): Promise<void> {
  const task = moveTask.value;
  const newDir = moveDir.value.trim();
  if (!task || !newDir || newDir === task.savePath) return;
  const relocate = moveRelocate.value;
  closeMove();
  // Not `run`: a move can take minutes and must not freeze the window.
  // The snapshot carries movingTo; events refresh it at start and end.
  pushLog(
    relocate
      ? `wskazywanie danych: ${taskTitle(task)} -> ${newDir}`
      : `przenoszenie: ${taskTitle(task)} -> ${newDir}`,
  );
  try {
    await invoke(relocate ? "relocate_task" : "move_task", {
      taskId: task.taskId,
      newDir,
    });
    pushLog(
      relocate
        ? `wskazano dane i sprawdzono: ${taskTitle(task)} -> ${newDir}`
        : `przeniesiono: ${taskTitle(task)} -> ${newDir}`,
    );
  } catch (error) {
    pushLog(`przenoszenie: ${describeError(error)}`, true);
  }
  await refresh().catch((error: unknown) => pushLog(`snapshot: ${describeError(error)}`, true));
}

async function copyNameFromMenu(): Promise<void> {
  const menu = contextMenu.value;
  if (!menu) return;
  const task = tasks.value.find((entry) => entry.taskId === menu.taskId) ?? null;
  closeContextMenu();
  if (!task) return;
  if (!navigator.clipboard) {
    pushLog(t("schowek: niedostępny"), true);
    return;
  }
  try {
    await navigator.clipboard.writeText(taskTitle(task));
    pushLog(`${t("skopiowano nazwę")}: ${taskTitle(task)}`);
  } catch (error) {
    pushLog(`schowek: ${describeError(error)}`, true);
  }
}

async function copyMagnetFromMenu(): Promise<void> {
  const menu = contextMenu.value;
  if (!menu) return;
  const task = tasks.value.find((entry) => entry.taskId === menu.taskId) ?? null;
  closeContextMenu();
  if (!task) return;
  if (!navigator.clipboard) {
    pushLog(t("schowek: niedostępny"), true);
    return;
  }
  try {
    const magnet = await invoke<string>("magnet_link", { taskId: task.taskId });
    await navigator.clipboard.writeText(magnet);
    pushLog(`skopiowano magnet: ${taskTitle(task)}`);
  } catch (error) {
    pushLog(`magnet: ${describeError(error)}`, true);
  }
}

async function exportTorrentFromMenu(): Promise<void> {
  const menu = contextMenu.value;
  if (!menu) return;
  const task = tasks.value.find((entry) => entry.taskId === menu.taskId) ?? null;
  closeContextMenu();
  if (!task) return;
  try {
    const saved = await invoke<string | null>("export_torrent", {
      taskId: task.taskId,
      suggestedName: `${taskTitle(task)}.torrent`,
    });
    if (saved) pushLog(`wyeksportowano .torrent: ${saved}`);
  } catch (error) {
    pushLog(`eksport .torrent: ${describeError(error)}`, true);
  }
}

/** Removes trackers picked in the details panel; no confirmation, the
 * editor can add them back. Statuses of removed URLs prune in the core. */
async function removeTrackers(urls: string[]): Promise<void> {
  const task = selectedTask.value;
  if (!task || urls.length === 0) return;
  const removed = new Set(urls);
  const trackers = task.trackers.filter((tracker) => !removed.has(tracker.url));
  await run("set_trackers", async () => {
    await invoke("set_trackers", { taskId: task.taskId, trackers });
    await refresh();
  });
}

async function saveTaskTrackers(trackers: TrackerDto[]): Promise<void> {
  const task = trackerTask.value;
  if (!task) return;
  await run("set_trackers", async () => {
    await invoke("set_trackers", { taskId: task.taskId, trackers });
    trackerTask.value = null;
    await refresh();
  });
}

watch(tasks, (value) => {
  selection.value = pruneSelection(
    selection.value,
    value.map((task) => task.taskId),
  );
});

watch(visibleTasks, (value) => {
  if (selection.value.active && value.some((task) => task.taskId === selection.value.active)) {
    return;
  }
  const first = value[0]?.taskId;
  selection.value = first ? selectOnly(first) : emptySelection();
});

onMounted(async () => {
  theme.value = cachedTheme();
  window.addEventListener("keydown", onKeydown);
  window.addEventListener("pointerdown", closeContextMenu);
  if (!available) return;
  pollTimer = window.setInterval(pollProgress, 1000);
  await run("start", async () => {
    disposers = await subscribe(applySnapshot, onEngineEvent);
    settings.value = await invoke<SettingsDto>("settings");
    if (!settings.value.lastSeenVersion) {
      // First start: record the version silently, no changelog banner.
      settings.value = await invoke<SettingsDto>("set_last_seen_version", {
        version: appVersion,
      });
    } else if (shouldShowChangelog(settings.value.lastSeenVersion, appVersion)) {
      updatedToVersion.value = appVersion;
    }
    theme.value = applyTheme(settings.value.theme);
    cacheTheme(theme.value);
    if (settings.value.checkUpdates) {
      // Fire and forget: a failed check is silence, never a startup error.
      void fetchNewerVersion(appVersion).then((found) => {
        newerVersion.value = found;
      });
    }
    const diagnostics = await invoke<DiagnosticsDto>("diagnostics");
    for (const warning of diagnostics.warnings) pushLog(`start: ${warning}`, true);
    await refresh();
  });
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  window.removeEventListener("pointerdown", closeContextMenu);
  if (refreshTimer !== undefined) window.clearTimeout(refreshTimer);
  if (pollTimer !== undefined) window.clearInterval(pollTimer);
  for (const dispose of disposers) dispose();
});
</script>

<template>
  <div class="app">
    <TitleBar />
    <div v-if="updatedToVersion" class="update-banner" role="status">
      <span>{{ t("Zaktualizowano do") }} {{ updatedToVersion }}</span>
      <button type="button" @click="openChangelog">{{ t("Zobacz, co nowego") }}</button>
      <button type="button" class="update-dismiss" :aria-label="t('Zamknij')" @click="markVersionSeen">
        ×
      </button>
    </div>
    <div v-if="newerVersion" class="update-banner" role="status">
      <span>{{ t("Dostępna ANOVA") }} {{ newerVersion }}</span>
      <button type="button" @click="openReleasePage">{{ t("Zobacz wydanie") }}</button>
      <button type="button" class="update-dismiss" :aria-label="t('Zamknij')" @click="newerVersion = null">
        ×
      </button>
    </div>
    <header class="toolbar">
      <div class="tools" role="toolbar" :aria-label="t('Zadania')">
        <div class="add-menu">
          <button
            type="button"
            class="primary"
            :disabled="!available || busy"
            :aria-expanded="addMenuOpen"
            @click="addMenuOpen = !addMenuOpen"
          >
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 3v10M3 8h10" /></svg>{{ t("Dodaj") }}<span class="caret" aria-hidden="true">▾</span>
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
                torrentFileInput?.click();
              "
            >
              {{ t("Plik .torrent…") }}
            </button>
          </div>
        </div>
        <span class="sep" aria-hidden="true"></span>
        <button
          type="button"
          :disabled="!toggleEnabled || busy"
          :title="
            (canResume ? t('Wznów zaznaczone') : t('Wstrzymaj zaznaczone')) +
            (selection.ids.length > 1 ? ` (${selection.ids.length})` : '')
          "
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
          v-if="metadataMissing"
          type="button"
          :disabled="!selectedTask || busy"
          @click="cancelSelected"
        >{{ t("Anuluj dodawanie") }}</button>
        <span class="sep" aria-hidden="true"></span>
        <button
          type="button"
          :disabled="selection.ids.length === 0 || busy"
          :title="
            t('Usuń zaznaczone') + (selection.ids.length > 1 ? ` (${selection.ids.length})` : '')
          "
          @click="requestRemove"
        >
          <svg viewBox="0 0 16 16" aria-hidden="true">
            <path d="M3 5h10M6 5V3h4v2M5 5l1 8h4l1-8" />
          </svg>{{ t("Usuń") }}</button>
        <span class="spacer"></span>
        <button
          type="button"
          class="icon"
          :disabled="!available || busy || !settings"
          :title="t('Ustawienia')"
          :aria-label="t('Ustawienia')"
          @click="settingsOpen = true"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <circle cx="12" cy="12" r="3" />
            <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
          </svg>
        </button>
      </div>
    </header>

    <section class="taskbar" aria-label="Filtry i limity">
      <div class="filters" role="group" :aria-label="t('Filtr zadań')">
        <button
          v-for="entry in filterOptions"
          :key="entry.id"
          type="button"
          :class="{ on: filter === entry.id }"
          :aria-pressed="filter === entry.id"
          @click="filter = entry.id; categoryFilter = null"
        >
          {{ t(entry.label) }} <span class="count">{{ counts[entry.id] }}</span>
        </button>
        <button
          v-for="entry in settings?.categories ?? []"
          :key="entry.name"
          type="button"
          :class="{ on: categoryFilter === entry.name }"
          :aria-pressed="categoryFilter === entry.name"
          @click="categoryFilter = categoryFilter === entry.name ? null : entry.name"
        >
          {{ t(entry.name) }} <span class="count">{{ categoryCounts.get(entry.name) ?? 0 }}</span>
        </button>
      </div>
      <input
        v-model="query"
        class="search"
        type="search"
        :placeholder="t('Szukaj zadań…')"
        :aria-label="t('Szukaj zadań')"
      />
    </section>

    <p v-if="!available" class="notice">
      {{ t("Ten widok wymaga okna ANOVA (brak window.__TAURI__).") }}
    </p>
    <TaskTable
      v-else
      :tasks="visibleTasks"
      :total="tasks.length"
      :selected-ids="selection.ids"
      :active-id="selection.active"
      @row-click="onRowClick"
      @marquee="onMarquee"
      @menu="openTaskMenu"
      @open-folder="openTaskFolder"
    />

    <div
      v-if="available"
      class="panel-splitter"
      role="separator"
      aria-orientation="horizontal"
      :aria-label="t('Zmień wysokość dolnego panelu')"
      :title="t('Przeciągnij, aby zmienić wysokość panelu')"
      @pointerdown="startPanelResize"
    ></div>
    <BottomPanel
      v-if="available"
      :task="selectedTask"
      :activity="activityEntries"
      :style="{ flexBasis: `${bottomHeight}px`, height: `${bottomHeight}px` }"
        @selection="applySelection"
        @priority="applyPriority"
        @open-file="openFile"
      @limits="applyTaskLimits"
      @edit-trackers="openTrackerEditor(selectedTask)"
      @remove-trackers="removeTrackers"
    />

    <footer class="statusbar">
      <span class="status-counts">
        {{ t("Zadania") }}: {{ tasks.length }}
        <template v-if="visibleTasks.length !== tasks.length">
          · widoczne: {{ visibleTasks.length }}
        </template>
        · {{ t("Aktywne") }}: {{ activeCount }}
        <template v-if="selection.ids.length > 1">
          · zaznaczone: {{ selection.ids.length }}
        </template>
      </span>
      <span class="status-rates">
        <span :class="['rate-down', { active: totalDownRate > 0 }]">
          ↓ {{ formatSpeed(totalDownRate) }}
        </span>
        <span :class="['rate-up', { active: totalUpRate > 0 }]">
          ↑ {{ formatSpeed(totalUpRate) }}
        </span>
      </span>
      <div class="bar-limits" :title="t('Globalny limit sesji; 0 oznacza brak limitu')">
        <span class="limits-label">{{ t("Limity sesji") }}</span>
        <label>
          <span class="rate-down">↓</span>
          <input
            v-model="limitDown"
            type="number"
            @input="limitDownDirty = true"
            min="0"
            step="16"
            aria-label="Limit pobierania w KiB/s"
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
            :aria-label="t('Limit wysyłania w KiB/s')"
          />
          KiB/s
        </label>
        <button type="button" :disabled="!available || busy" @click="applyBarLimits">{{ t("Zastosuj") }}</button>
      </div>
    </footer>

    <div class="resize n" @mousedown.prevent="startResize('North')"></div>
    <div class="resize s" @mousedown.prevent="startResize('South')"></div>
    <div class="resize w" @mousedown.prevent="startResize('West')"></div>
    <div class="resize e" @mousedown.prevent="startResize('East')"></div>
    <div class="resize nw" @mousedown.prevent="startResize('NorthWest')"></div>
    <div class="resize ne" @mousedown.prevent="startResize('NorthEast')"></div>
    <div class="resize sw" @mousedown.prevent="startResize('SouthWest')"></div>
    <div class="resize se" @mousedown.prevent="startResize('SouthEast')"></div>

    <input
      ref="torrentFileInput"
      type="file"
      accept=".torrent,application/x-bittorrent"
      class="file-input"
      @change="onTorrentFilePicked"
    />
    <AddPanel
      v-if="addMode"
      :mode="addMode ?? 'magnet'"
      :download-dir="settings?.downloadDir ?? ''"
      :categories="settings?.categories ?? []"
      :initial-file="initialTorrentFile"
      @close="
        addMode = null;
        initialTorrentFile = null;
      "
      @added="onAdded"
      @already-added="onAlreadyAdded"
    />

    <div v-if="changelogOpen" class="overlay" @click.self="markVersionSeen">
      <div class="dialog changelog" role="dialog" aria-modal="true">
        <h2>{{ t("Co nowego w ANOVA") }} {{ appVersion }}</h2>
        <div class="form">
          <p v-if="changelogLoading" class="hint">{{ t("Wczytywanie…") }}</p>
          <div
            v-else-if="changelogNotes"
            class="changelog-notes"
            @click="onChangelogClick"
            v-html="renderMarkdownLite(changelogNotes)"
          ></div>
          <p v-else class="hint">
            {{ t("Nie udało się pobrać notatek wydania.") }}
            <button type="button" @click="openCurrentReleasePage">
              {{ t("Zobacz wydanie") }}
            </button>
          </p>
          <div class="dialog-actions">
            <button type="button" class="primary" @click="markVersionSeen">
              {{ t("Zamknij") }}
            </button>
          </div>
        </div>
      </div>
    </div>
    <SettingsPanel
      v-if="settingsOpen && settings"
      :settings="settings"
      :theme="theme"
      @close="settingsOpen = false"
      @theme="chooseTheme"
      @limits="applyLimits"
      @download-dir="saveDownloadDir"
      @categories="saveCategories"
      @close-to-tray="saveCloseToTray"
      @check-updates="saveCheckUpdates"
      @ipfilter-path="noteIpfilterPath"
    />

    <div
      v-if="contextMenu"
      class="context-menu"
      role="menu"
      aria-label="Akcje zadania"
      :style="{ left: `${contextMenu.x}px`, top: `${contextMenu.y}px` }"
      @pointerdown.stop
      @click.stop
    >
      <button
        type="button"
        role="menuitem"
        :disabled="!toggleEnabled"
        @click="toggleFromMenu"
      >
        {{ canResume ? t("Wznów") : t("Wstrzymaj") }}
      </button>
      <div class="menu-sep" role="separator"></div>
      <button
        type="button"
        role="menuitem"
        :disabled="!selectedTask?.savePath"
        @click="openFolderFromMenu"
      >{{ t("Otwórz folder docelowy") }}</button>
      <button type="button" role="menuitem" :disabled="!canMove" @click="moveFromMenu(false)">{{ t("Zmień katalog docelowy…") }}</button>
      <button type="button" role="menuitem" :disabled="!canMove" @click="moveFromMenu(true)">{{ t("Wskaż istniejące dane…") }}</button>
      <button type="button" role="menuitem" :disabled="!selectedTask" @click="copyNameFromMenu">{{ t("Kopiuj nazwę") }}</button>
      <button type="button" role="menuitem" :disabled="!selectedTask" @click="toggleSequentialFromMenu">
        {{ selectedTask?.sequential ? "✓ " : "" }}{{ t("Pobieranie sekwencyjne") }}
      </button>
      <button
        v-for="entry in settings?.categories ?? []"
        :key="entry.name"
        type="button"
        role="menuitem"
        :disabled="!selectedTask"
        @click="setCategoryFromMenu(entry.name)"
      >
        {{ selectedTask?.category === entry.name ? "✓ " : "" }}{{ t("Kategoria") }}: {{ t(entry.name) }}
      </button>
      <button type="button" role="menuitem" :disabled="!selectedTask" @click="newCategoryFromMenu">{{ t("Nowa kategoria…") }}</button>
      <button
        v-if="selectedTask?.category"
        type="button"
        role="menuitem"
        @click="setCategoryFromMenu(null)"
      >{{ t("Bez kategorii") }}</button>
      <button type="button" role="menuitem" :disabled="!selectedTask" @click="copyMagnetFromMenu">{{ t("Kopiuj magnet") }}</button>
      <button
        type="button"
        role="menuitem"
        :disabled="!canMove"
        @click="exportTorrentFromMenu"
      >{{ t("Eksportuj .torrent…") }}</button>
      <div class="menu-sep" role="separator"></div>
      <button type="button" role="menuitem" :disabled="!canRecheck" @click="recheckFromMenu">{{ t("Wymuś ponowne sprawdzenie") }}</button>
      <button type="button" role="menuitem" :disabled="!canReannounce" @click="reannounceFromMenu">{{ t("Wymuś reannounce trackerów") }}</button>
      <div class="menu-sep" role="separator"></div>
      <button type="button" role="menuitem" @click="editTrackersFromMenu">{{ t("Edytuj trackery…") }}</button>
      <button type="button" role="menuitem" class="danger" @click="removeFromMenu">{{ t("Usuń…") }}</button>
    </div>

    <TrackerEditor
      v-if="trackerTask"
      :trackers="trackerTask.trackers"
      @close="trackerTask = null"
      @save="saveTaskTrackers"
    />

    <div v-if="moveTask" class="overlay">
      <div class="dialog confirm" role="dialog" aria-modal="true" aria-labelledby="move-title">
        <h2 id="move-title">{{ moveRelocate ? t("Wskaż istniejące dane") : t("Zmień katalog docelowy") }}</h2>
        <div class="form">
          <p class="confirm-text">
            <template v-if="moveRelocate">{{ t("Zadanie") }}<strong>{{ taskTitle(moveTask) }}</strong> {{ t("wskaże dane już obecne") }}
              {{ t("we wskazanym katalogu zamiast") }} <strong>{{ moveTask.savePath }}</strong>.
              {{ t("Pliki nie będą przenoszone; ich zawartość zostanie sprawdzona kawałek po kawałku, a brakujące części pobiorą się ponownie.") }}
            </template>
            <template v-else>{{ t("Dane zadania") }}<strong>{{ taskTitle(moveTask) }}</strong> {{ t("zostaną przeniesione") }}
              {{ t("z") }} <strong>{{ moveTask.savePath }}</strong> {{ t("do nowego katalogu.") }}
            </template>
          </p>
          <div class="fields">
            <input
              v-model="moveDir"
              class="grow"
              placeholder="C:\\…"
              autocomplete="off"
              :aria-label="t('Nowy katalog docelowy')"
              @keydown.enter="confirmMove"
            />
            <button type="button" @click="browseMoveDir">{{ t("Przeglądaj…") }}</button>
          </div>
          <p class="hint">
            <template v-if="moveRelocate">
              {{ t("Katalog musi już istnieć. Dane w obecnym miejscu zostaną nietknięte.") }}
            </template>
            <template v-else>
              {{ t("Aktywne zadanie zostanie na czas przenoszenia wstrzymane i wznowione po zakończeniu.") }} {{ t("Jeśli cel już istnieje, przeniesienie zostanie odrzucone, a dane zostaną w obecnym miejscu.") }}
            </template>
          </p>
          <div class="dialog-actions">
            <button type="button" @click="closeMove">{{ t("Anuluj") }}</button>
            <button
              type="button"
              class="primary"
              :disabled="!moveDir.trim() || moveDir.trim() === moveTask.savePath"
              @click="confirmMove"
            >
              {{ moveRelocate ? t("Wskaż i sprawdź") : t("Przenieś dane") }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <div v-if="removeOpen && removeTargets.length > 0" class="overlay">
      <div
        class="dialog confirm"
        role="dialog"
        aria-modal="true"
        aria-labelledby="remove-title"
      >
        <h2 id="remove-title">
          {{ removeTargets.length === 1 ? t("Usuń zadanie") : t("Usuń zadania") }}
        </h2>
        <div class="form">
          <p class="confirm-text">
            <template v-if="removeTargets.length === 1">{{ t("Usunąć") }}<strong>{{ taskTitle(removeTargets[0]) }}</strong> {{ t("z listy?") }}
            </template>
            <template v-else>{{ t("Usunąć") }}<strong>{{ taskCountLabel(removeTargets.length) }}</strong> {{ t("z listy?") }}
            </template>
          </p>
          <label class="check">
            <input v-model="removeDeleteData" type="checkbox" :disabled="busy" />{{ t("Usuń też pobrane pliki") }}</label>
          <p class="hint">{{ t("Bez tej opcji pliki zostaną na dysku. Usunięcia zadania nie można cofnąć.") }}</p>
          <div class="dialog-actions">
            <button type="button" :disabled="busy" @click="closeRemove">{{ t("Anuluj") }}</button>
            <button type="button" class="danger" :disabled="busy" @click="confirmRemove">{{ t("Usuń") }}</button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
