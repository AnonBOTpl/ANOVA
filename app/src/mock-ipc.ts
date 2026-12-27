// Browser preview data, used only when the page runs outside the Tauri
// window with `?mock=1` (vite dev server + Chrome). It lets the UI be
// clicked, dragged and screenshotted without the engine; nothing here ships
// in the real window, where `window.__TAURI__` always exists.

import type {
  ActivityEventDto,
  DiagnosticsDto,
  LimitsDto,
  PreviewDto,
  PreviewStartDto,
  SettingsDto,
  SnapshotDto,
  TaskDto,
} from "./types";

const GiB = 1024 ** 3;
const MiB = 1024 ** 2;

function task(partial: Partial<TaskDto> & Pick<TaskDto, "taskId" | "state">): TaskDto {
  return {
    savePath: "C:\\Users\\Admin\\Downloads",
    movingTo: null,
    sequential: false,
    category: null,
    paused: false,
    name: null,
    files: [],
    downloadedBytes: 0,
    uploadedBytes: 0,
    downloadRate: 0,
    uploadRate: 0,
    limits: { downloadBps: 0, uploadBps: 0 },
    trackers: [{ url: "udp://tracker.example:1337/announce", tier: 0 }],
    trackerStatuses: [
      {
        url: "udp://tracker.example:1337/announce",
        state: "working",
        peers: 50,
        seeds: 12,
        leechers: 50,
        message: null,
        updatedAt: Math.floor(Date.now() / 1000) - 95,
      },
    ],
    peers: 0,
    seeds: 0,
    leechers: 0,
    totalBytes: 0,
    wantedBytes: 0,
    wantedDoneBytes: 0,
    progress: null,
    addedAtMs: 0,
    infoHash: null,
    pieceCount: 0,
    pieceLength: 0,
    ...partial,
  };
}

const tasks: TaskDto[] = [
  task({
    taskId: "mock-downloading",
    state: { type: "downloading" },
    files: [{ index: 0, path: "debian-13.2.0-amd64-netinst.iso", size: 700 * MiB, selected: true, priority: 4, downloaded: 0 }],
    totalBytes: 700 * MiB,
    wantedBytes: 700 * MiB,
    wantedDoneBytes: 434 * MiB,
    downloadedBytes: 434 * MiB,
    uploadedBytes: 96 * MiB,
    downloadRate: 8.4 * MiB,
    uploadRate: 1.2 * MiB,
    peers: 38,
    seeds: 12,
    leechers: 50,
    progress: 0.62,
    trackers: [
      { url: "udp://martwy.example:6969/announce", tier: 0 },
      { url: "udp://tracker.example:1337/announce", tier: 0 },
      { url: "https://ostrzega.example/announce", tier: 1 },
      { url: "udp://nowy.example:6969/announce", tier: 1 },
      { url: "udp://drugi.example:1337/announce", tier: 0 },
    ],
    trackerStatuses: [
      {
        url: "udp://martwy.example:6969/announce",
        state: "error",
        peers: null,
        seeds: null,
        leechers: null,
        message: "unreachable",
        updatedAt: Math.floor(Date.now() / 1000) - 300,
      },
      {
        url: "udp://tracker.example:1337/announce",
        state: "working",
        peers: 50,
        seeds: 12,
        leechers: 50,
        message: null,
        updatedAt: Math.floor(Date.now() / 1000) - 95,
      },
      {
        url: "https://ostrzega.example/announce",
        state: "warning",
        peers: 7,
        seeds: null,
        leechers: null,
        message: "tracker prosi o rzadsze announce",
        updatedAt: Math.floor(Date.now() / 1000) - 40,
      },
      {
        url: "udp://drugi.example:1337/announce",
        state: "working",
        peers: 21,
        seeds: 5,
        leechers: 16,
        message: null,
        updatedAt: Math.floor(Date.now() / 1000) - 120,
      },
    ],
  }),
  task({
    taskId: "mock-seeding",
    state: { type: "seeding" },
    files: [{ index: 0, path: "ubuntu-24.04.3-desktop-amd64.iso", size: 6 * GiB, selected: true, priority: 4, downloaded: 0 }],
    totalBytes: 6 * GiB,
    wantedBytes: 6 * GiB,
    wantedDoneBytes: 6 * GiB,
    downloadedBytes: 6 * GiB,
    uploadedBytes: 11 * GiB,
    uploadRate: 2.1 * MiB,
    peers: 9,
    seeds: 210,
    leechers: 34,
    progress: 1,
  }),
  task({
    taskId: "mock-paused",
    state: { type: "paused" },
    paused: true,
    files: [
      { index: 0, path: "archiwum-zdjec/rodzina-2024.zip", size: 2 * GiB, selected: true, priority: 4, downloaded: 2 * GiB },
      { index: 1, path: "archiwum-zdjec/filmy.zip", size: 4 * GiB, selected: false, priority: 0, downloaded: 0 },
    ],
    totalBytes: 6 * GiB,
    wantedBytes: 2 * GiB,
    wantedDoneBytes: 368 * MiB,
    downloadedBytes: 368 * MiB,
    progress: 0.18,
    trackerStatuses: [],
  }),
  task({
    taskId: "mock-metadata",
    state: { type: "fetchingMetadata" },
    trackerStatuses: [
      {
        url: "udp://tracker.example:1337/announce",
        state: "warning",
        peers: 7,
        seeds: null,
        leechers: null,
        message: "tracker prosi o rzadsze announce",
        updatedAt: Math.floor(Date.now() / 1000) - 20,
      },
    ],
    peers: 4,
    seeds: 2,
    leechers: 7,
  }),
  task({
    taskId: "mock-error",
    state: { type: "error", message: "tracker odrzucił połączenie" },
    files: [{ index: 0, path: "stary-backup.tar.gz", size: 900 * MiB, selected: true, priority: 4, downloaded: 0 }],
    totalBytes: 900 * MiB,
    wantedBytes: 900 * MiB,
    wantedDoneBytes: 120 * MiB,
    downloadedBytes: 120 * MiB,
    progress: 0.13,
    trackerStatuses: [
      {
        url: "udp://tracker.example:1337/announce",
        state: "error",
        peers: null,
        seeds: null,
        leechers: null,
        message: "unregistered torrent",
        updatedAt: Math.floor(Date.now() / 1000) - 640,
      },
    ],
  }),
];

let settings: SettingsDto = {
  limits: { downloadBytesPerSec: 0, uploadBytesPerSec: 0 },
  downloadDir: "C:\\Users\\Admin\\Downloads",
  categories: [{ name: "Filmy", dir: "D:\\Filmy" }, { name: "Muzyka", dir: "" }],
  theme: "grafit",
  closeToTray: true,
  checkUpdates: true,
  ipfilterPath: null,
  lastSeenVersion: null,
};

let sequence = 0;
let bannedIps: string[] = ["192.0.2.99"];

const mockNow = Math.floor(Date.now() / 1000);
let activityId = 0;
function activityEntry(
  partial: Partial<ActivityEventDto> & Pick<ActivityEventDto, "category" | "level" | "message">,
): ActivityEventDto {
  activityId += 1;
  return {
    id: activityId,
    taskId: "mock-downloading",
    count: 1,
    firstAt: mockNow - 600,
    lastAt: mockNow - 600,
    ...partial,
  };
}

/** Every category, a merged repeat series, and one session-wide entry. */
const activity: ActivityEventDto[] = [
  activityEntry({ category: "task", level: "info", message: "Dodano zadanie", firstAt: mockNow - 900, lastAt: mockNow - 900 }),
  activityEntry({ category: "task", level: "info", message: "Pobrano metadane", firstAt: mockNow - 880, lastAt: mockNow - 880 }),
  activityEntry({ category: "tracker", level: "error", message: "Tracker udp://martwy.example:6969/announce: unregistered torrent", firstAt: mockNow - 640, lastAt: mockNow - 640 }),
  activityEntry({ category: "tracker", level: "warning", message: "Tracker https://ostrzega.example/announce: tracker prosi o rzadsze announce", firstAt: mockNow - 300, lastAt: mockNow - 40, count: 3 }),
  activityEntry({ category: "hash", level: "warning", message: "Kawałek nie przeszedł weryfikacji hash, pobierany ponownie", firstAt: mockNow - 240, lastAt: mockNow - 120, count: 2 }),
  activityEntry({ category: "peer", level: "info", message: "Połączono z peerem", firstAt: mockNow - 500, lastAt: mockNow - 15, count: 38 }),
  activityEntry({ category: "peer", level: "info", message: "Rozłączono peera", firstAt: mockNow - 420, lastAt: mockNow - 60, count: 9 }),
  activityEntry({ category: "piece", level: "info", message: "Ukończono kawałek", firstAt: mockNow - 800, lastAt: mockNow - 5, count: 1240 }),
  activityEntry({ category: "error", level: "warning", taskId: null, message: "Mapowanie portu (UPnP/NAT-PMP) nie powiodło się", firstAt: mockNow - 700, lastAt: mockNow - 700 }),
  activityEntry({ category: "task", level: "info", taskId: "mock-seeding", message: "Pobieranie ukończone", firstAt: mockNow - 3600, lastAt: mockNow - 3600 }),
];

export function mockSnapshot(): SnapshotDto {
  sequence += 1;
  return {
    sequence,
    limits: {
      downloadBps: settings.limits.downloadBytesPerSec,
      uploadBps: settings.limits.uploadBytesPerSec,
    },
    tasks: structuredClone(tasks),
    activity: structuredClone(activity),
  };
}

/** Advances the downloading task a little so rates and bars feel alive. */
export function mockTick(): void {
  const active = tasks[0];
  if (active.state.type !== "downloading") return;
  const step = 2 * MiB;
  active.wantedDoneBytes = Math.min(active.wantedBytes, active.wantedDoneBytes + step);
  active.downloadedBytes += step;
  active.uploadedBytes += step / 7;
  active.progress = active.wantedDoneBytes / active.wantedBytes;
  active.downloadRate = (7.5 + Math.random() * 2) * MiB;
  // Repeats merge: the piece/peer counters grow instead of new rows.
  const now = Math.floor(Date.now() / 1000);
  for (const entry of activity) {
    if (entry.category === "piece") {
      entry.count += 7;
      entry.lastAt = now;
    }
    if (entry.message === "Połączono z peerem") {
      entry.count += 1;
      entry.lastAt = now;
    }
  }
}

export async function mockInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  switch (command) {
    case "snapshot":
      return mockSnapshot() as T;
    case "peers":
      return [
        {
          ip: "203.0.113.7",
          port: 6881,
          connection: "µTP",
          flags: "D H P",
          client: "qBittorrent 5.0.0",
          progressPermille: 1000,
          downloadRate: 512 * 1024,
          uploadRate: 0,
          downloadedBytes: 42 * 1024 * 1024,
          uploadedBytes: 0,
        },
        {
          ip: "198.51.100.23",
          port: 51413,
          connection: "BT",
          flags: "u I X",
          client: "Transmission 4.0.5",
          progressPermille: 437,
          downloadRate: 0,
          uploadRate: 128 * 1024,
          downloadedBytes: 0,
          uploadedBytes: 8 * 1024 * 1024,
        },
      ] as T;
    case "pick_ipfilter_file":
      return "D:\\Archiwum\\ipfilter.dat" as T;
    case "set_ipfilter_file":
      settings = {
        ...settings,
        ipfilterPath: typeof args?.path === "string" ? args.path : null,
      };
      return (settings.ipfilterPath ? 12345 : 0) as T;
    case "ipfilter_count":
      return (settings.ipfilterPath ? 12345 : 0) as T;
    case "open_bans_file":
      return undefined as T;
    case "list_bans":
      return [...bannedIps] as T;
    case "ban_peer": {
      const ip = String(args?.ip ?? "").trim();
      if (ip && !bannedIps.includes(ip)) bannedIps = [...bannedIps, ip];
      return [...bannedIps] as T;
    }
    case "unban_peer": {
      const ip = String(args?.ip ?? "");
      bannedIps = bannedIps.filter((banned) => banned !== ip);
      return [...bannedIps] as T;
    }
    case "settings":
      return structuredClone(settings) as T;
    case "diagnostics":
      return { warnings: [] } satisfies DiagnosticsDto as T;
    case "set_theme":
      settings = { ...settings, theme: String(args?.theme ?? settings.theme) };
      return structuredClone(settings) as T;
    case "set_close_to_tray":
      settings = { ...settings, closeToTray: Boolean(args?.enabled ?? settings.closeToTray) };
      return structuredClone(settings) as T;
    case "set_check_updates":
      settings = { ...settings, checkUpdates: Boolean(args?.enabled ?? settings.checkUpdates) };
      return structuredClone(settings) as T;
    case "set_last_seen_version":
      settings = { ...settings, lastSeenVersion: String(args?.version ?? settings.lastSeenVersion) };
      return structuredClone(settings) as T;
    case "open_external_url":
    case "open_release_page":
      return undefined as T;
    case "set_download_dir":
      settings = { ...settings, downloadDir: String(args?.path ?? settings.downloadDir) };
      return structuredClone(settings) as T;
    case "start_preview":
      return { status: "started", previewId: "mock-preview" } as PreviewStartDto as T;
    case "preview_status":
      return {
        previewId: "mock-preview",
        state: { type: "downloading" },
        savePath: "C:\\Users\\Admin\\Downloads",
        files: [
          { index: 0, path: "przykladowy-pakiet/film.mkv", size: 734003200, selected: true, priority: 4, downloaded: 0 },
          { index: 1, path: "przykladowy-pakiet/napisy.pl.srt", size: 92160, selected: true, priority: 4, downloaded: 0 },
          { index: 2, path: "przykladowy-pakiet/napisy.en.srt", size: 87040, selected: true, priority: 4, downloaded: 0 },
          { index: 3, path: "przykladowy-pakiet/extras/zwiastun.mp4", size: 52428800, selected: true, priority: 4, downloaded: 0 },
          { index: 4, path: "przykladowy-pakiet/extras/okladka.jpg", size: 1048576, selected: true, priority: 4, downloaded: 0 },
        ],
        trackers: [{ url: "udp://tracker.example:1337/announce", tier: 0 }],
        downloadedBytes: 0,
        totalBytes: 787660800,
      } as PreviewDto as T;
    case "commit_preview":
    case "cancel_preview":
      return undefined as T;
    case "set_session_limits": {
      const next = args as unknown as LimitsDto;
      settings = {
        ...settings,
        limits: { downloadBytesPerSec: next.downloadBps, uploadBytesPerSec: next.uploadBps },
      };
      return next as T;
    }
    case "set_torrent_limits": {
      const found = tasks.find((item) => item.taskId === args?.taskId);
      if (found) {
        found.limits = {
          downloadBps: Number(args?.downloadBps ?? 0),
          uploadBps: Number(args?.uploadBps ?? 0),
        };
      }
      return undefined as T;
    }
    case "set_selection": {
      const found = tasks.find((item) => item.taskId === args?.taskId);
      if (found && Array.isArray(args?.selected)) {
        const selected = new Set(args.selected as number[]);
        for (const file of found.files) file.selected = selected.has(file.index);
      }
      return undefined as T;
    }
    case "set_trackers": {
      const found = tasks.find((item) => item.taskId === args?.taskId);
      if (found && Array.isArray(args?.trackers)) {
        // Args arrive as Vue reactive proxies; structuredClone in the
        // snapshot would choke on them, so store a plain copy.
        found.trackers = JSON.parse(JSON.stringify(args.trackers)) as TaskDto["trackers"];
        const kept = new Set(found.trackers.map((tracker) => tracker.url));
        found.trackerStatuses = found.trackerStatuses.filter((status) => kept.has(status.url));
      }
      return undefined as T;
    }
    case "pause":
    case "resume": {
      const found = tasks.find((item) => item.taskId === args?.taskId);
      if (found) {
        found.paused = command === "pause";
        found.state = { type: command === "pause" ? "paused" : "downloading" };
      }
      return undefined as T;
    }
    case "set_file_priorities": {
      const task = tasks.find((entry) => entry.taskId === args?.taskId);
      const priorities = (args?.priorities as [number, number][]) ?? [];
      if (task) {
        for (const [index, priority] of priorities) {
          const file = task.files.find((entry) => entry.index === index);
          if (file) {
            file.priority = priority;
            file.selected = priority !== 0;
          }
        }
      }
      return undefined as T;
    }
    case "set_category": {
      const task = tasks.find((entry) => entry.taskId === args?.taskId);
      if (task) task.category = (args?.category as string | null) ?? null;
      return undefined as T;
    }
    case "set_categories": {
      settings = { ...settings, categories: (args?.categories as SettingsDto["categories"]) ?? [] };
      return structuredClone(settings) as T;
    }
    case "set_sequential":
    case "set_preview_trackers":
    case "open_task_folder":
    case "open_path":
      return undefined as T;
    case "magnet_link":
      return "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=mock" as T;
    case "export_torrent":
      return "D:\\Archiwum\\mock.torrent" as T;
    case "pick_directory":
      return "D:\\Archiwum" as T;
    case "relocate_task":
    case "move_task": {
      const found = tasks.find((item) => item.taskId === args?.taskId);
      const newDir = typeof args?.newDir === "string" ? args.newDir : "";
      if (found && newDir) {
        found.movingTo = newDir;
        await new Promise((resolve) => setTimeout(resolve, 3000));
        found.savePath = newDir;
        found.movingTo = null;
      }
      return undefined as T;
    }
    case "remove": {
      const index = tasks.findIndex((item) => item.taskId === args?.taskId);
      if (index >= 0) tasks.splice(index, 1);
      return undefined as T;
    }
    default:
      return undefined as T;
  }
}
