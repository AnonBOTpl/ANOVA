// Typed access to the Tauri bridge. `withGlobalTauri` is on, so the window
// talks to Rust through `window.__TAURI__` without an npm package.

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

function bridge(): TauriBridge {
  const api = window.__TAURI__;
  if (!api) {
    throw new Error("Ta strona działa tylko w oknie ANOVA (brak window.__TAURI__).");
  }
  return api;
}

export function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return bridge().core.invoke<T>(command, args);
}

export function listen<T>(name: string, handler: (payload: T) => void): Promise<() => void> {
  return bridge().event.listen<T>(name, (event) => handler(event.payload));
}

/** The current window. Only call this when `hasTauri()` is true. */
export function currentWindow(): WindowHandle {
  return bridge().window.getCurrentWindow();
}

export async function snapshot(): Promise<SnapshotDto> {
  return invoke<SnapshotDto>("snapshot");
}

/** Subscribes to the first snapshot and the stream of engine events. */
export async function subscribe(
  onSnapshot: (snapshot: SnapshotDto) => void,
  onEvent: (event: EventEnvelope) => void,
): Promise<Array<() => void>> {
  const offSnapshot = await listen<SnapshotDto>(SNAPSHOT_EVENT, onSnapshot);
  const offEvent = await listen<EventEnvelope>(EVENT_CHANNEL, onEvent);
  return [offSnapshot, offEvent];
}
