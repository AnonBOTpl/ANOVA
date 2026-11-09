import { taskTitle } from "./format.ts";
import type { TaskDto } from "./types";

export type TaskFilter = "all" | "active" | "done" | "paused";

const ACTIVE_STATES = [
  "downloading",
  "fetchingMetadata",
  "checkingFiles",
  "checkingResumeData",
];

/** The pause intent wins: a paused task is never counted as active. */
export function isPausedTask(task: TaskDto): boolean {
  return task.paused || task.state.type === "paused";
}

export function isActiveTask(task: TaskDto): boolean {
  return !task.paused && ACTIVE_STATES.includes(task.state.type);
}

export function isDoneTask(task: TaskDto): boolean {
  return task.state.type === "finished" || task.state.type === "seeding";
}

function matchesQuery(task: TaskDto, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return (
    taskTitle(task).toLowerCase().includes(needle) ||
    task.taskId.toLowerCase().includes(needle)
  );
}

/** One task against the selected tab and the search text. */
export function matchTask(task: TaskDto, filter: TaskFilter, query: string): boolean {
  if (filter === "active" && !isActiveTask(task)) return false;
  if (filter === "done" && !isDoneTask(task)) return false;
  if (filter === "paused" && !isPausedTask(task)) return false;
  return matchesQuery(task, query);
}

export function filterTasks(tasks: TaskDto[], filter: TaskFilter, query: string): TaskDto[] {
  return tasks.filter((task) => matchTask(task, filter, query));
}

export interface TaskCounts {
  all: number;
  active: number;
  done: number;
  paused: number;
}

/** Counts always describe the whole list, never the filtered view. */
export function countTasks(tasks: TaskDto[]): TaskCounts {
  return {
    all: tasks.length,
    active: tasks.filter(isActiveTask).length,
    done: tasks.filter(isDoneTask).length,
    paused: tasks.filter(isPausedTask).length,
  };
}

export function totalRates(tasks: TaskDto[]): { download: number; upload: number } {
  return tasks.reduce(
    (sum, task) => ({
      download: sum.download + task.downloadRate,
      upload: sum.upload + task.uploadRate,
    }),
    { download: 0, upload: 0 },
  );
}

/** KiB/s typed in the bar; empty or invalid means "no limit" (0). */
export function kibInputToBps(raw: string): number {
  const kib = Number(raw);
  return Number.isFinite(kib) && kib > 0 ? Math.round(kib * 1024) : 0;
}
