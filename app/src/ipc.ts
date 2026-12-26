import { t } from "./i18n.ts";
// Typed access to the Tauri bridge. `withGlobalTauri` is on, so the window
// talks to Rust through `window.__TAURI__` without an npm package.

import { mockInvoke, mockSnapshot, mockTick } from "./mock-ipc";
import type { EventEnvelope, SnapshotDto } from "./types";

export type ResizeDirection =
  | "East"
  | "North"
  | "NorthEast"
  | "NorthWest"
  | "South"
  | "SouthEast"
  | "SouthWest"
  | "West";

/** The window methods the custom title bar needs; the window is frameless. */
export interface WindowHandle {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  isMaximized(): Promise<boolean>;
  startDragging(): Promise<void>;
  startResizeDragging(direction: ResizeDirection): Promise<void>;
  onResized(handler: () => void): Promise<() => void>;
}

interface TauriBridge {
  core: {
    invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  };
  event: {
    listen<T>(
      name: string,
      handler: (event: { payload: T }) => void,
    ): Promise<() => void>;
  };
  window: {
    getCurrentWindow(): WindowHandle;
  };
}

declare global {
  interface Window {
    __TAURI__?: TauriBridge;
  }
}

export const SNAPSHOT_EVENT = "engine-snapshot";
export const EVENT_CHANNEL = "engine-event";

export function hasTauri(): boolean {
  return Boolean(window.__TAURI__);
}

/**
 * Browser preview (`vite dev` + `?mock=1`): sample data instead of the
 * engine, so the UI can be exercised in Chrome. Never true in the real
 * window, where the Tauri bridge always exists.
 */
export function isMockPreview(): boolean {
  return !hasTauri() && new URLSearchParams(window.location.search).has("mock");
}

function bridge(): TauriBridge {
  const api = window.__TAURI__;
  if (!api) {
    throw new Error(t("Ta strona działa tylko w oknie ANOVA (brak window.__TAURI__)."));
  }
  return api;
}

export function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (isMockPreview()) return mockInvoke<T>(command, args);
  return bridge().core.invoke<T>(command, args);
}

export function listen<T>(name: string, handler: (payload: T) => void): Promise<() => void> {
  return bridge().event.listen<T>(name, (event) => handler(event.payload));
}

/** The current window. Only call this when `hasTauri()` is true. */
export function currentWindow(): WindowHandle {
  return bridge().window.getCurrentWindow();
}

/** File lists ride along only for the selected task. */
export async function snapshot(taskId?: string | null): Promise<SnapshotDto> {
  return invoke<SnapshotDto>("snapshot", { taskId: taskId ?? null });
}

/** Subscribes to the first snapshot and the stream of engine events. */
export async function subscribe(
  onSnapshot: (snapshot: SnapshotDto) => void,
  onEvent: (event: EventEnvelope) => void,
): Promise<Array<() => void>> {
  if (isMockPreview()) {
    onSnapshot(mockSnapshot());
    const timer = window.setInterval(() => {
      mockTick();
      onSnapshot(mockSnapshot());
    }, 1000);
    return [() => window.clearInterval(timer)];
  }
  const offSnapshot = await listen<SnapshotDto>(SNAPSHOT_EVENT, onSnapshot);
  const offEvent = await listen<EventEnvelope>(EVENT_CHANNEL, onEvent);
  return [offSnapshot, offEvent];
}
