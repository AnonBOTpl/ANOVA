import type { ActivityCategory, ActivityEventDto, ActivityLevel } from "./types";

export const ACTIVITY_CATEGORIES: { id: ActivityCategory; label: string }[] = [
  { id: "task", label: "Zadania" },
  { id: "tracker", label: "Trackery" },
  { id: "peer", label: "Peerowie" },
  { id: "piece", label: "Kawałki" },
  { id: "hash", label: "Hashe" },
  { id: "error", label: "Błędy" },
];

export const ACTIVITY_LEVELS: { id: ActivityLevel; label: string }[] = [
  { id: "info", label: "Info" },
  { id: "warning", label: "Ostrzeżenia" },
  { id: "error", label: "Błędy" },
];

/** Calm by default: peers and pieces are opt-in, they arrive in bursts. */
export const DEFAULT_ACTIVITY_CATEGORIES: ActivityCategory[] = [
  "task",
  "tracker",
  "hash",
  "error",
];

export function categoryLabel(category: ActivityCategory): string {
  return ACTIVITY_CATEGORIES.find((entry) => entry.id === category)?.label ?? category;
}

/**
 * Entries for one task plus session-wide ones, filtered by the enabled
 * categories and levels, newest first.
 */
export function filterActivity(
  entries: ActivityEventDto[],
  taskId: string | null,
  categories: ReadonlySet<ActivityCategory>,
  levels: ReadonlySet<ActivityLevel>,
): ActivityEventDto[] {
  return entries
    .filter(
      (entry) =>
        (entry.taskId === null || entry.taskId === taskId) &&
        categories.has(entry.category) &&
        levels.has(entry.level),
    )
    .sort((a, b) => b.lastAt - a.lastAt || b.id - a.id);
}

export function activityTimeLabel(unixSecs: number): string {
  return new Date(unixSecs * 1000).toLocaleTimeString("pl-PL", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}
