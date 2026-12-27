// Shapes the window receives from the Rust shell. Kept in step with
// `src-tauri/src/ipc.rs`: any change there must be mirrored here.

export type StateType =
  | "fetchingMetadata"
  | "checkingFiles"
  | "checkingResumeData"
  | "awaitingSelection"
  | "downloading"
  | "finished"
  | "seeding"
  | "paused"
  | "notRunning"
  | "error"
  | "unknown";

export type TorrentState =
  | { type: Exclude<StateType, "error"> }
  | { type: "error"; message: string };

export interface FileDto {
  index: number;
  path: string;
  size: number;
  selected: boolean;
  /** 0 = do not download, 1 = low, 4 = normal, 7 = high. */
  priority: number;
  downloaded: number;
}

export interface TaskDto {
  taskId: string;
  state: TorrentState;
  savePath: string;
  /** Destination while data is moving; null when settled. */
  movingTo: string | null;
  sequential: boolean;
  category: string | null;
  paused: boolean;
  /** Display name; files arrive only for the selected task. */
  name: string | null;
  files: FileDto[];
  downloadedBytes: number;
  uploadedBytes: number;
  /** Payload rates of the running session, bytes per second. */
  downloadRate: number;
  uploadRate: number;
  /** Per-torrent caps; zero means the session limit is the only cap. */
  limits: LimitsDto;
  /** Complete tracker list for this task. */
  trackers: TrackerDto[];
  /** Last known status per tracker URL; joined with `trackers` by URL. */
  trackerStatuses: TrackerStatusDto[];
  /** Peers connected right now. */
  peers: number;
  /** Seeds the swarm reports. */
  seeds: number;
  /** Leechers the swarm still reports as unfinished. */
  leechers: number;
  totalBytes: number;
  wantedBytes: number;
  wantedDoneBytes: number;
  /** `null` until something is wanted; never render it as zero percent. */
  progress: number | null;
  addedAtMs: number;
  infoHash: string | null;
  pieceCount: number;
  pieceLength: number;
}

export interface LimitsDto {
  downloadBps: number;
  uploadBps: number;
}

export interface TrackerDto {
  url: string;
  tier: number;
}

export type TrackerState = "unknown" | "working" | "warning" | "error";

/** Merged tracker-alert status; `null` counts mean "not reported yet". */
export interface TrackerStatusDto {
  url: string;
  state: TrackerState;
  /** Peers the last successful announce returned. */
  peers: number | null;
  /** Seeds from the last scrape. */
  seeds: number | null;
  /** Leechers from the last scrape. */
  leechers: number | null;
  /** The tracker's own failure reason or warning. */
  message: string | null;
  /** Unix seconds of the last merged update. */
  updatedAt: number;
}

/** One connected peer of the selected task, polled while the tab is open. */
export interface PeerDto {
  ip: string;
  port: number;
  /** "BT", "µTP" or "Web seed". */
  connection: string;
  /** qBittorrent-style flag letters, e.g. "D H P". */
  flags: string;
  client: string;
  /** How much of the torrent the peer has, in permille (0..1000). */
  progressPermille: number;
  downloadRate: number;
  uploadRate: number;
  downloadedBytes: number;
  uploadedBytes: number;
}

export type ActivityCategory = "task" | "tracker" | "peer" | "piece" | "hash" | "error";
export type ActivityLevel = "info" | "warning" | "error";

/** One merged activity entry; repeats arrive as `count`, not new rows. */
export interface ActivityEventDto {
  id: number;
  /** `null` for session-wide events. */
  taskId: string | null;
  category: ActivityCategory;
  level: ActivityLevel;
  message: string;
  count: number;
  firstAt: number;
  lastAt: number;
}

export interface SnapshotDto {
  sequence: number;
  limits: LimitsDto;
  tasks: TaskDto[];
  activity: ActivityEventDto[];
}

/** `settings.json` as returned by the `settings` command. */
export interface CategoryDto {
  name: string;
  dir: string;
}

export interface SettingsDto {
  limits: { downloadBytesPerSec: number; uploadBytesPerSec: number };
  downloadDir: string;
  categories: CategoryDto[];
  /** One of the ids in `theme.ts`; the shell rejects anything else. */
  theme: string;
  /** Closing the window hides it to the tray; transfers keep running. */
  closeToTray: boolean;
  /** Ask GitHub at startup whether a newer release exists. */
  checkUpdates: boolean;
  /** Chosen eMule-style ipfilter.dat blocklist, if any. */
  ipfilterPath: string | null;
  /** Last version whose release notes were seen; null on first start. */
  lastSeenVersion: string | null;
}

/** One line of the window's own log, shown in the bottom panel. */
export interface LogEntry {
  id: number;
  text: string;
  bad: boolean;
  /** Unix seconds. */
  at: number;
}

export interface AddOutcomeDto {
  taskId: string;
  isDuplicate: boolean;
}

/** Per-torrent switches sent when a preview is committed. */
export interface AdvancedOptionsDto {
  superSeeding: boolean;
  sequential: boolean;
  disablePex: boolean;
  disableDht: boolean;
}

/** Everything the add dialog decided, sent as one `request` object. */
export interface CommitPreviewDto {
  previewId: string;
  selected: number[];
  savePath?: string;
  paused: boolean;
  advanced: AdvancedOptionsDto;
  trackers: TrackerDto[];
  limits: LimitsDto;
}

/** A transient handle from `start_preview`; it is never a task. */
export type PreviewStartDto =
  | { status: "started"; previewId: string }
  | { status: "reuse"; previewId: string }
  | { status: "alreadyAdded"; taskId: string };

/** `preview_status` for the add dialog. */
export interface PreviewDto {
  previewId: string;
  state: TorrentState;
  savePath: string;
  files: FileDto[];
  trackers: TrackerDto[];
  downloadedBytes: number;
  totalBytes: number;
}

export interface DiagnosticsDto {
  warnings: string[];
}

export interface IpcErrorDto {
  code: string;
  message: string;
  taskId?: string | null;
}

export type EventKind =
  | { type: "taskAdded"; taskId: string; duplicate: boolean }
  | { type: "metadataReceived"; taskId: string; files: FileDto[] }
  | { type: "pauseChanged"; taskId: string; paused: boolean }
  | { type: "selectionChanged"; taskId: string; selected: number[] }
  | { type: "taskError"; taskId: string; message: string }
  | { type: "limitsChanged"; limits: LimitsDto }
  | { type: "torrentLimitsChanged"; taskId: string; limits: LimitsDto }
  | { type: "trackersChanged"; taskId: string; trackers: TrackerDto[] }
  | { type: "trackerStatusChanged"; taskId: string; status: TrackerStatusDto }
  | { type: "taskRemoved"; taskId: string }
  | { type: "activityChanged"; event: ActivityEventDto }
  | { type: "shutdown" }
  | { type: "unknown" };

/** The versioned envelope every engine event arrives in. */
export interface EventEnvelope {
  v: number;
  sequence: number;
  kind: EventKind;
}
