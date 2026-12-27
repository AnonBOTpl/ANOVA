import type { TaskDto, TorrentState, TrackerState } from "./types";
import { t } from "./i18n.ts";

const STATE_LABELS: Record<string, string> = {
  fetchingMetadata: "Pobieranie metadanych",
  checkingFiles: "Sprawdzanie plików",
  checkingResumeData: "Sprawdzanie danych wznowienia",
  awaitingSelection: "Wybierz pliki",
  downloading: "Pobieranie",
  finished: "Ukończone",
  seeding: "Seedowanie",
  paused: "Wstrzymane",
  notRunning: "Nieuruchomione",
  unknown: "Nieznany",
};

/** Colour role of a state, resolved to a palette token by the stylesheet. */
export type StateTone = "run" | "done" | "warn" | "err" | "idle";

function formatNumber(value: number, digits: number): string {
  return value.toLocaleString("pl-PL", {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
}

export function formatBytes(bytes: number): string {
  if (!bytes) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${formatNumber(value, unit === 0 ? 0 : 1)} ${units[unit]}`;
}

/** `0` is the engine's "no limit", never "zero bytes per second". */
export function formatRate(bytesPerSecond: number): string {
  return bytesPerSecond === 0 ? t("brak limitu") : `${formatBytes(bytesPerSecond)}/s`;
}

/** A task rate: here zero means idle, so it must not read as "no limit". */
export function formatSpeed(bytesPerSecond: number): string {
  return bytesPerSecond === 0 ? "—" : `${formatBytes(bytesPerSecond)}/s`;
}

export function stateLabel(state: TorrentState | undefined): string {
  if (!state) return t("Nieznany");
  if (state.type === "error") return `${t("Błąd")}: ${t(state.message)}`;
  return t(STATE_LABELS[state.type] ?? state.type);
}

/** Row label: a move in flight outranks the torrent state. */
export function taskStateLabel(task: Pick<TaskDto, "state" | "movingTo">): string {
  return task.movingTo ? t("Przenoszenie…") : stateLabel(task.state);
}

const TRACKER_LABELS: Record<TrackerState, string> = {
  unknown: "Oczekiwanie",
  working: "Działa",
  warning: "Ostrzeżenie",
  error: "Błąd",
};

export function trackerStateLabel(state: TrackerState | undefined): string {
  return t(TRACKER_LABELS[state ?? "unknown"]);
}

export function trackerStateTone(state: TrackerState | undefined): StateTone {
  switch (state) {
    case "working":
      return "done";
    case "warning":
      return "warn";
    case "error":
      return "err";
    default:
      return "idle";
  }
}

/** "przed chwilą" / "2 min temu" / "3 godz. temu" for a unix-seconds stamp. */
export function agoLabel(updatedAt: number, nowSeconds: number): string {
  if (!updatedAt) return "—";
  const seconds = Math.max(0, nowSeconds - updatedAt);
  if (seconds < 45) return t("przed chwilą");
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} ${t("min temu")}`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours} ${t("godz. temu")}`;
  return `${Math.round(hours / 24)} ${t("dni temu")}`;
}

export function stateTone(state: TorrentState | undefined): StateTone {
  switch (state?.type) {
    case "downloading":
    case "checkingFiles":
    case "checkingResumeData":
      return "run";
    case "finished":
    case "seeding":
      return "done";
    case "awaitingSelection":
    case "paused":
      return "warn";
    case "error":
      return "err";
    case "fetchingMetadata":
      return "run";
    default:
      return "idle";
  }
}

/**
 * Progress text that stays honest when nothing is wanted yet: a torrent still
 * fetching metadata has no percentage, and `null` must never become `0 %`.
 */
export function progressLabel(task: TaskDto): string {
  return task.progress === null ? "—" : `${formatNumber(task.progress * 100, 1)} %`;
}

/** Width of the progress fill; zero when there is nothing to measure. */
export function progressWidth(task: TaskDto): string {
  if (task.progress === null) return "0%";
  const percent = Math.min(100, Math.max(0, task.progress * 100));
  return `${percent}%`;
}

function formatDuration(totalSeconds: number): string {
  const seconds = Math.max(0, Math.round(totalSeconds));
  if (seconds < 60) return `${seconds} s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  return `${Math.floor(minutes / 60)} ${t("g")} ${minutes % 60} min`;
}

/**
 * Estimated time left. It stays "—" whenever an estimate would be a guess:
 * unknown progress, a finished task, a paused one, or no payload arriving.
 */
export function etaLabel(task: TaskDto): string {
  if (task.progress === null || task.progress >= 1) return "—";
  if (task.downloadRate === 0) return "—";
  if (task.paused || ["paused", "notRunning"].includes(task.state.type)) return "—";
  const remaining = Math.max(0, task.wantedBytes - task.wantedDoneBytes);
  if (remaining === 0) return "—";
  return formatDuration(remaining / task.downloadRate);
}

function peerWord(peers: number): string {
  if (peers === 1) return "peer";
  const lastTwo = peers % 100;
  const last = peers % 10;
  if (last >= 2 && last <= 4 && (lastTwo < 12 || lastTwo > 14)) return t("peery");
  return t("peerów");
}

/**
 * The one-line summary under the task name: state in words first, then only
 * the numbers that mean something right now (progress, ETA, ratio, peers).
 * Anything unknown is left out rather than rendered as a placeholder.
 */
export function taskMeta(task: TaskDto): string {
  const parts = [stateLabel(task.state)];
  if (task.progress !== null && task.progress < 1) {
    parts.push(progressLabel(task));
  }
  const eta = etaLabel(task);
  if (eta !== "—") parts.push(`ETA ${eta}`);
  if (
    (task.state.type === "seeding" || task.state.type === "finished") &&
    task.downloadedBytes > 0
  ) {
    parts.push(`ratio ${formatNumber(task.uploadedBytes / task.downloadedBytes, 2)}`);
  }
  if (task.peers > 0) parts.push(`${task.peers} ${peerWord(task.peers)}`);
  return parts.join(" · ");
}

/**
 * Name shown in the table. Before the metadata arrives there is no file list,
 * so the short task id is the only honest label.
 */
export function taskTitle(task: TaskDto): string {
  if (task.name) return task.name;
  const first = task.files[0];
  if (!first) return task.taskId.slice(0, 16);
  const normalized = first.path.replace(/\\/g, "/");
  const cut = normalized.indexOf("/");
  return cut > 0 ? normalized.slice(0, cut) : normalized;
}

/** Turns a rejected command into the stable `code: message` line we log. */
export function describeError(error: unknown): string {
  if (error && typeof error === "object") {
    const value = error as { code?: unknown; message?: unknown };
    const code = typeof value.code === "string" ? value.code : "error";
    const message =
      typeof value.message === "string" ? value.message : JSON.stringify(error);
    return `${code}: ${message}`;
  }
  return String(error);
}
