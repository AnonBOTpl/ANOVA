import type { FileDto, TaskDto } from "./types";

/** Applies a wanted set to the file rows without touching their other data. */
export function withFileSelection(
  files: readonly FileDto[],
  selected: readonly number[],
): FileDto[] {
  const wanted = new Set(selected);
  return files.map((file) => {
    const isSelected = wanted.has(file.index);
    return file.selected === isSelected ? file : { ...file, selected: isSelected };
  });
}

/** Applies the user's choice to one task before the engine confirms it. */
export function withTaskSelection(
  tasks: readonly TaskDto[],
  taskId: string,
  selected: readonly number[],
): TaskDto[] {
  return tasks.map((task) =>
    task.taskId === taskId ? { ...task, files: withFileSelection(task.files, selected) } : task,
  );
}

interface SelectionSyncOptions {
  send: (taskId: string, selected: number[]) => Promise<void>;
  refresh: () => Promise<void>;
  onError: (taskId: string, error: unknown) => void;
}

/**
 * Keeps the UI on the newest selection while the engine catches up.
 *
 * `set_selection` is asynchronous and a poll may return a snapshot from before
 * the command was applied. The overlay hides those stale flags, and requests
 * are coalesced so rapid clicks cannot race each other.
 */
export class SelectionSync {
  private readonly send: (taskId: string, selected: number[]) => Promise<void>;
  private readonly refresh: () => Promise<void>;
  private readonly onError: (taskId: string, error: unknown) => void;
  private readonly desired = new Map<string, number[]>();
  private readonly active = new Set<string>();

  constructor(options: SelectionSyncOptions) {
    this.send = options.send;
    this.refresh = options.refresh;
    this.onError = options.onError;
  }

  /** Records a choice and starts sending it; the newest choice wins. */
  request(taskId: string, selected: readonly number[]): void {
    this.desired.set(taskId, [...selected]);
    if (!this.active.has(taskId)) void this.flush(taskId);
  }

  /** Re-applies pending choices to a snapshot that may predate them. */
  overlay(tasks: readonly TaskDto[]): TaskDto[] {
    return tasks.map((task) => {
      const selected = this.desired.get(task.taskId);
      return selected ? { ...task, files: withFileSelection(task.files, selected) } : task;
    });
  }

  private async flush(taskId: string): Promise<void> {
    this.active.add(taskId);
    try {
      while (true) {
        const selected = this.desired.get(taskId);
        if (!selected) break;
        try {
          await this.send(taskId, selected);
          await this.refresh();
        } catch (error) {
          // A newer click may have replaced this request; only the current
          // choice is abandoned when the engine rejects it.
          if (this.desired.get(taskId) === selected) {
            this.desired.delete(taskId);
            this.onError(taskId, error);
          }
          continue;
        }
        if (this.desired.get(taskId) === selected) this.desired.delete(taskId);
      }
    } finally {
      this.active.delete(taskId);
      if (this.desired.has(taskId)) void this.flush(taskId);
    }
  }
}
