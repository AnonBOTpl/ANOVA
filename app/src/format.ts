import type { TorrentState } from "./types";

const STATE_LABELS: Record<string, string> = {
  fetchingMetadata: "Pobieranie metadanych",
  checkingFiles: "Sprawdzanie plików",
  checkingResumeData: "Sprawdzanie danych wznowienia",
  awaitingSelection: "Czeka na wybór plików",
  downloading: "Pobieranie",
  finished: "Ukończone",
  seeding: "Seedowanie",
  paused: "Wstrzymane",
  notRunning: "Nieuruchomione",
  unknown: "Nieznany",
};

export function formatBytes(bytes: number): string {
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

export function stateLabel(state: TorrentState | undefined): string {
  if (!state) return "Nieznany";
  if (state.type === "error") return `Błąd: ${state.message}`;
  return STATE_LABELS[state.type] ?? state.type;
}

export function isErrorState(state: TorrentState | undefined): boolean {
  return state?.type === "error";
}

/** Progress text that stays honest when nothing is wanted yet. */
export function progressText(progress: number | null): string {
  return progress === null ? "—" : `${(progress * 100).toFixed(1)}%`;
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
