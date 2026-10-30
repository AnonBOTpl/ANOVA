// Panel diagnostyczny etapu 3: wyłącznie `window.__TAURI__`, bez npm i Vue.

const tauri = window.__TAURI__;

const STATE_LABELS = {
  fetchingMetadata: "Pobieranie metadanych",
  checkingFiles: "Sprawdzanie plików",
  checkingResumeData: "Sprawdzanie danych wznowienia",
  awaitingSelection: "Czeka na wybór plików",
  downloading: "Pobieranie",
  finished: "Ukończone",
  seeding: "Seedowanie",
  paused: "Wstrzymane",
  notRunning: "Nieuruchomione",
  error: "Błąd",
  unknown: "Nieznany",
};

function formatBytes(bytes) {
  if (!bytes) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(unit === 0 ? 0 : 1)} ${units[unit]}`;
}

function stateLabel(state) {
  if (!state) return "Nieznany";
  if (state.type === "error") return `Błąd: ${state.message}`;
  return STATE_LABELS[state.type] ?? state.type;
}

function logEvent(eventsEl, text, bad) {
  const row = document.createElement("div");
  row.className = bad ? "event bad" : "event";
  row.textContent = text;
  eventsEl.prepend(row);
  while (eventsEl.childElementCount > 80) {
    eventsEl.lastElementChild.remove();
  }
}

function describeError(error) {
  if (error && typeof error === "object") {
    const code = error.code ?? "error";
    const message = error.message ?? JSON.stringify(error);
    return `${code}: ${message}`;
  }
  return String(error);
}

function boot() {
  const eventsEl = document.getElementById("events");
  if (!tauri) {
    document.getElementById("tasks").textContent =
      "Ten panel wymaga okna ANOVA (brak window.__TAURI__).";
    return;
  }

  const { invoke } = tauri.core;
  const { listen } = tauri.event;
  const tasksEl = document.getElementById("tasks");
  const emptyEl = document.getElementById("empty");
  const downloadDirEl = document.getElementById("download-dir");
  const downInput = document.getElementById("limit-down");
  const upInput = document.getElementById("limit-up");
  const downloadInput = document.getElementById("download-dir-input");

  let tasks = [];
  let limitsFilled = false;
  let refreshTimer = null;

  function taskCard(task) {
    const card = document.createElement("article");
    card.className = "task";
    card.dataset.task = task.taskId;

    const head = document.createElement("div");
    head.className = "task-head";

    const title = document.createElement("div");
    const name = document.createElement("strong");
    const firstFile = task.files[0]?.path ?? task.taskId.slice(0, 16);
    name.textContent = firstFile;
    name.title = firstFile;
    const id = document.createElement("span");
    id.className = "muted mono";
    id.textContent = task.taskId.slice(0, 12);
    title.append(name, id);

    const badge = document.createElement("span");
    badge.className = "badge";
    badge.textContent = stateLabel(task.state);
    if (task.state?.type === "error") badge.classList.add("bad");

    head.append(title, badge);
    card.append(head);

    const stats = document.createElement("p");
    stats.className = "muted stats";
    const progress = task.progress === null ? "—" : `${(task.progress * 100).toFixed(1)}%`;
    stats.textContent =
      `postęp ${progress} · wybrane ${formatBytes(task.wantedDoneBytes)} / ${formatBytes(task.wantedBytes)}` +
      ` · torrent ${formatBytes(task.totalBytes)}` +
      ` · pobrano ${formatBytes(task.downloadedBytes)} · wysłano ${formatBytes(task.uploadedBytes)}`;
    card.append(stats);

    if (task.files.length > 0) {
      const list = document.createElement("ul");
      list.className = "files";
      for (const file of task.files) {
        const item = document.createElement("li");
        const label = document.createElement("label");
        const box = document.createElement("input");
        box.type = "checkbox";
        box.dataset.index = String(file.index);
        box.checked = file.selected;
        const text = document.createElement("span");
        text.textContent = `${file.path} (${formatBytes(file.size)})`;
        label.append(box, text);
        item.append(label);
        list.append(item);
      }
      card.append(list);
      card.append(actionButton("apply-selection", "Zastosuj wybór plików"));
    }

    const actions = document.createElement("div");
    actions.className = "task-actions";
    if (task.paused) {
      actions.append(actionButton("resume", "Wznów"));
    } else {
      actions.append(actionButton("pause", "Wstrzymaj"));
    }
    actions.append(actionButton("cancel_add", "Anuluj dodawanie"));
    actions.append(actionButton("remove", "Usuń zadanie"));
    actions.append(actionButton("remove-data", "Usuń z danymi", "danger"));
    card.append(actions);

    return card;
  }

  function actionButton(action, label, extraClass) {
    const button = document.createElement("button");
    button.dataset.action = action;
    button.textContent = label;
    if (extraClass) button.classList.add(extraClass);
    return button;
  }

  function render() {
    document.getElementById("task-count").textContent = String(tasks.length);
    emptyEl.hidden = tasks.length > 0;
    tasksEl.replaceChildren(...tasks.map(taskCard));
  }

  function applySnapshot(snapshot) {
    tasks = snapshot.tasks ?? [];
    document.getElementById("sequence").textContent = `seq ${snapshot.sequence}`;
    if (!limitsFilled) {
      downInput.value = String(Math.round(snapshot.limits.downloadBps / 1024));
      upInput.value = String(Math.round(snapshot.limits.uploadBps / 1024));
      limitsFilled = true;
    }
    render();
  }

  async function refresh() {
    applySnapshot(await invoke("snapshot"));
  }

  function scheduleRefresh() {
    if (refreshTimer) return;
    refreshTimer = setTimeout(() => {
      refreshTimer = null;
      refresh().catch((error) => logEvent(eventsEl, `snapshot: ${describeError(error)}`, true));
    }, 150);
  }

  async function run(label, action) {
    try {
      await action();
    } catch (error) {
      logEvent(eventsEl, `${label}: ${describeError(error)}`, true);
    }
  }

  tasksEl.addEventListener("click", (event) => {
    const button = event.target.closest("button[data-action]");
    if (!button) return;
    const card = button.closest(".task");
    const taskId = card?.dataset.task;
    if (!taskId) return;
    const action = button.dataset.action;

    if (action === "apply-selection") {
      const selected = [...card.querySelectorAll("input[type=checkbox]:checked")].map((box) =>
        Number(box.dataset.index),
      );
      run("set_selection", async () => {
        await invoke("set_selection", { taskId, selected });
        await refresh();
      });
      return;
    }
    if (action === "remove-data") {
      if (!window.confirm("Usunąć zadanie razem z pobranymi danymi?")) return;
      run("remove", async () => {
        await invoke("remove", { taskId, deleteData: true });
        await refresh();
      });
      return;
    }
    if (action === "remove") {
      run("remove", async () => {
        await invoke("remove", { taskId, deleteData: false });
        await refresh();
      });
      return;
    }
    run(action, async () => {
      await invoke(action, { taskId });
      await refresh();
    });
  });

  document.getElementById("add-magnet").addEventListener("click", () => {
    const magnet = document.getElementById("magnet").value.trim();
    if (!magnet) return;
    run("add", async () => {
      const outcome = await invoke("add", { magnet });
      logEvent(eventsEl, `dodano ${outcome.taskId}${outcome.isDuplicate ? " (duplikat)" : ""}`);
      await refresh();
    });
  });

  document.getElementById("add-torrent").addEventListener("click", () => {
    const torrentPath = document.getElementById("torrent-path").value.trim();
    if (!torrentPath) return;
    run("add", async () => {
      const outcome = await invoke("add", { torrentPath });
      logEvent(eventsEl, `dodano ${outcome.taskId}${outcome.isDuplicate ? " (duplikat)" : ""}`);
      await refresh();
    });
  });

  document.getElementById("apply-limits").addEventListener("click", () => {
    const downloadBps = Math.round(Number(downInput.value) * 1024);
    const uploadBps = Math.round(Number(upInput.value) * 1024);
    run("set_session_limits", async () => {
      const limits = await invoke("set_session_limits", { downloadBps, uploadBps });
      logEvent(eventsEl, `limity: ${limits.downloadBps} / ${limits.uploadBps} B/s`);
      await refresh();
    });
  });

  document.getElementById("save-download-dir").addEventListener("click", () => {
    const path = downloadInput.value.trim();
    if (!path) return;
    run("set_download_dir", async () => {
      const settings = await invoke("set_download_dir", { path });
      downloadInput.value = settings.downloadDir;
      downloadDirEl.textContent = `Katalog pobierania: ${settings.downloadDir}`;
      logEvent(eventsEl, `katalog pobierania: ${settings.downloadDir}`);
    });
  });

  document.getElementById("refresh").addEventListener("click", () => {
    run("snapshot", refresh);
  });

  document.getElementById("shutdown").addEventListener("click", () => {
    run("shutdown", () => invoke("shutdown"));
  });

  listen("engine-snapshot", (event) => applySnapshot(event.payload));
  listen("engine-event", (event) => {
    const envelope = event.payload;
    const kind = envelope.kind ?? {};
    const detail = kind.taskId ? ` ${kind.taskId.slice(0, 12)}` : "";
    const message = kind.message ? ` — ${kind.message}` : "";
    logEvent(
      eventsEl,
      `#${envelope.sequence} v${envelope.v} ${kind.type}${detail}${message}`,
      kind.type === "taskError",
    );
    scheduleRefresh();
  });

  invoke("settings")
    .then((settings) => {
      downloadDirEl.textContent = `Katalog pobierania: ${settings.downloadDir}`;
      downloadInput.value = settings.downloadDir;
    })
    .catch((error) => logEvent(eventsEl, `settings: ${describeError(error)}`, true));

  invoke("diagnostics")
    .then((diagnostics) => {
      for (const warning of diagnostics.warnings ?? []) {
        logEvent(eventsEl, `start: ${warning}`, true);
      }
    })
    .catch((error) => logEvent(eventsEl, `diagnostics: ${describeError(error)}`, true));

  refresh().catch((error) => logEvent(eventsEl, `snapshot: ${describeError(error)}`, true));
}

boot();
