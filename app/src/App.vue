<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import TaskCard from "./components/TaskCard.vue";
import { describeError } from "./format";
import { hasTauri, invoke, snapshot, subscribe } from "./ipc";
import type {
  AddOutcomeDto,
  DiagnosticsDto,
  EventEnvelope,
  LimitsDto,
  SettingsDto,
  SnapshotDto,
  TaskDto,
} from "./types";

const available = hasTauri();

const tasks = ref<TaskDto[]>([]);
const sequence = ref(0);
const downloadDir = ref("—");
const magnet = ref("");
const torrentPath = ref("");
const downKiB = ref("0");
const upKiB = ref("0");
const downloadInput = ref("");
const events = ref<Array<{ text: string; bad: boolean }>>([]);

let limitsFilled = false;
let refreshTimer: number | undefined;
let disposers: Array<() => void> = [];

function logEvent(text: string, bad = false): void {
  events.value = [{ text, bad }, ...events.value].slice(0, 80);
}

function applySnapshot(value: SnapshotDto): void {
  tasks.value = value.tasks;
  sequence.value = value.sequence;
  if (!limitsFilled) {
    downKiB.value = String(Math.round(value.limits.downloadBps / 1024));
    upKiB.value = String(Math.round(value.limits.uploadBps / 1024));
    limitsFilled = true;
  }
}

async function refresh(): Promise<void> {
  applySnapshot(await snapshot());
}

function scheduleRefresh(): void {
  if (refreshTimer !== undefined) return;
  refreshTimer = window.setTimeout(() => {
    refreshTimer = undefined;
    refresh().catch((error: unknown) => logEvent(`snapshot: ${describeError(error)}`, true));
  }, 150);
}

async function run(label: string, action: () => Promise<unknown>): Promise<void> {
  try {
    await action();
  } catch (error) {
    logEvent(`${label}: ${describeError(error)}`, true);
  }
}

async function addMagnet(): Promise<void> {
  const value = magnet.value.trim();
  if (!value) return;
  await run("add", async () => {
    const outcome = await invoke<AddOutcomeDto>("add", { magnet: value });
    logEvent(`dodano ${outcome.taskId}${outcome.isDuplicate ? " (duplikat)" : ""}`);
    await refresh();
  });
}

async function addTorrent(): Promise<void> {
  const value = torrentPath.value.trim();
  if (!value) return;
  await run("add", async () => {
    const outcome = await invoke<AddOutcomeDto>("add", { torrentPath: value });
    logEvent(`dodano ${outcome.taskId}${outcome.isDuplicate ? " (duplikat)" : ""}`);
    await refresh();
  });
}

async function applyLimits(): Promise<void> {
  const downloadBps = Math.round(Number(downKiB.value) * 1024);
  const uploadBps = Math.round(Number(upKiB.value) * 1024);
  await run("set_session_limits", async () => {
    const limits = await invoke<LimitsDto>("set_session_limits", { downloadBps, uploadBps });
    logEvent(`limity: ${limits.downloadBps} / ${limits.uploadBps} B/s`);
    await refresh();
  });
}

async function saveDownloadDir(): Promise<void> {
  const path = downloadInput.value.trim();
  if (!path) return;
  await run("set_download_dir", async () => {
    const settings = await invoke<SettingsDto>("set_download_dir", { path });
    downloadInput.value = settings.downloadDir;
    downloadDir.value = settings.downloadDir;
    logEvent(`katalog pobierania: ${settings.downloadDir}`);
  });
}

async function handleAction(
  taskId: string,
  action: string,
  selected?: number[],
): Promise<void> {
  if (action === "apply-selection") {
    await run("set_selection", async () => {
      await invoke("set_selection", { taskId, selected: selected ?? [] });
      await refresh();
    });
    return;
  }
  if (action === "remove-data") {
    if (!window.confirm("Usunąć zadanie razem z pobranymi danymi?")) return;
    await run("remove", async () => {
      await invoke("remove", { taskId, deleteData: true });
      await refresh();
    });
    return;
  }
  if (action === "remove") {
    await run("remove", async () => {
      await invoke("remove", { taskId, deleteData: false });
      await refresh();
    });
    return;
  }
  await run(action, async () => {
    await invoke(action, { taskId });
    await refresh();
  });
}

async function shutdown(): Promise<void> {
  await run("shutdown", () => invoke("shutdown"));
}

function onEngineEvent(envelope: EventEnvelope): void {
  const kind = envelope.kind;
  const taskId = "taskId" in kind ? ` ${kind.taskId.slice(0, 12)}` : "";
  const message = kind.type === "taskError" ? ` — ${kind.message}` : "";
  logEvent(`#${envelope.sequence} v${envelope.v} ${kind.type}${taskId}${message}`, kind.type === "taskError");
  scheduleRefresh();
}

onMounted(async () => {
  if (!available) return;
  await run("start", async () => {
    disposers = await subscribe(applySnapshot, onEngineEvent);
    const settings = await invoke<SettingsDto>("settings");
    downloadDir.value = settings.downloadDir;
    downloadInput.value = settings.downloadDir;

    const diagnostics = await invoke<DiagnosticsDto>("diagnostics");
    for (const warning of diagnostics.warnings) {
      logEvent(`start: ${warning}`, true);
    }
    await refresh();
  });
});

onUnmounted(() => {
  if (refreshTimer !== undefined) window.clearTimeout(refreshTimer);
  for (const dispose of disposers) dispose();
});
</script>

<template>
  <header class="bar">
    <div class="brand">
      <span class="mark">A</span>
      <div>
        <h1>ANOVA</h1>
        <p class="muted">Panel diagnostyczny silnika</p>
      </div>
    </div>
    <div class="bar-actions">
      <button class="ghost" type="button" @click="run('snapshot', refresh)">Odśwież snapshot</button>
      <button class="danger" type="button" @click="shutdown">Zamknij silnik</button>
    </div>
  </header>

  <main>
    <p v-if="!available" class="card muted">Ten panel wymaga okna ANOVA (brak window.__TAURI__).</p>

    <template v-else>
      <section class="card">
        <h2>Dodaj zadanie</h2>
        <div class="field">
          <label for="magnet">Magnet</label>
          <div class="inline">
            <input id="magnet" v-model="magnet" placeholder="magnet:?xt=urn:btih:…" autocomplete="off" />
            <button type="button" @click="addMagnet">Dodaj</button>
          </div>
        </div>
        <div class="field">
          <label for="torrent-path">Plik .torrent (ścieżka)</label>
          <div class="inline">
            <input
              id="torrent-path"
              v-model="torrentPath"
              placeholder="C:\…\plik.torrent"
              autocomplete="off"
            />
            <button type="button" @click="addTorrent">Dodaj</button>
          </div>
        </div>
        <p class="muted">Katalog pobierania: {{ downloadDir }}</p>
      </section>

      <section class="card">
        <h2>Limity sesji</h2>
        <div class="limits">
          <label for="limit-down">Pobieranie (KiB/s)</label>
          <input id="limit-down" v-model="downKiB" type="number" min="0" step="16" />
          <label for="limit-up">Wysyłanie (KiB/s)</label>
          <input id="limit-up" v-model="upKiB" type="number" min="0" step="16" />
          <button type="button" @click="applyLimits">Zastosuj</button>
        </div>
        <p class="muted">0 oznacza brak limitu. Limit dotyczy całej sesji.</p>
      </section>

      <section class="card">
        <h2>Katalog pobierania</h2>
        <div class="inline">
          <input v-model="downloadInput" placeholder="C:\…" autocomplete="off" />
          <button type="button" @click="saveDownloadDir">Zapisz</button>
        </div>
        <p class="muted">Nowe zadania trafiają tutaj; istniejące zachowują zapisaną ścieżkę.</p>
      </section>

      <section class="card">
        <h2>Zadania <span class="pill">{{ tasks.length }}</span></h2>
        <div class="tasks">
          <TaskCard
            v-for="task in tasks"
            :key="task.taskId"
            :task="task"
            @action="(action, selected) => handleAction(task.taskId, action, selected)"
          />
        </div>
        <p v-if="tasks.length === 0" class="muted">Brak zadań. Dodaj magnet albo plik .torrent.</p>
      </section>

      <section class="card">
        <h2>Zdarzenia <span class="pill">seq {{ sequence }}</span></h2>
        <div class="events">
          <div
            v-for="(event, index) in events"
            :key="index"
            :class="['event', { bad: event.bad }]"
          >
            {{ event.text }}
          </div>
        </div>
      </section>
    </template>
  </main>
</template>
