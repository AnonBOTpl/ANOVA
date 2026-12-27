import { t } from "./i18n.ts";
import type { PeerDto } from "./types";

/** Columns of the Peers tab, in the qBittorrent order Michał picked. */
export type PeerColumnKey =
  | "ip"
  | "port"
  | "connection"
  | "flags"
  | "client"
  | "progress"
  | "downloadRate"
  | "uploadRate"
  | "downloaded"
  | "uploaded";

export const PEER_COLUMN_KEYS: PeerColumnKey[] = [
  "ip",
  "port",
  "connection",
  "flags",
  "client",
  "progress",
  "downloadRate",
  "uploadRate",
  "downloaded",
  "uploaded",
];

export interface PeerSort {
  key: PeerColumnKey;
  direction: "asc" | "desc";
}

/** Fastest download first: the peers that matter are at the top. */
export const DEFAULT_PEER_SORT: PeerSort = { key: "downloadRate", direction: "desc" };

function compareText(a: string, b: string): number {
  return a.localeCompare(b, undefined, { numeric: true });
}

function peerValue(peer: PeerDto, key: PeerColumnKey): string | number {
  switch (key) {
    case "ip":
      return peer.ip;
    case "port":
      return peer.port;
    case "connection":
      return peer.connection;
    case "flags":
      return peer.flags;
    case "client":
      return peer.client;
    case "progress":
      return peer.progressPermille;
    case "downloadRate":
      return peer.downloadRate;
    case "uploadRate":
      return peer.uploadRate;
    case "downloaded":
      return peer.downloadedBytes;
    case "uploaded":
      return peer.uploadedBytes;
  }
}

/**
 * Sorted copy; ties fall back to IP and port so rows do not jump around
 * between the one-second polls when rates are equal.
 */
export function sortPeers(peers: readonly PeerDto[], sort: PeerSort): PeerDto[] {
  const sign = sort.direction === "asc" ? 1 : -1;
  return [...peers].sort((a, b) => {
    const av = peerValue(a, sort.key);
    const bv = peerValue(b, sort.key);
    const primary =
      typeof av === "number" && typeof bv === "number" ? av - bv : compareText(String(av), String(bv));
    if (primary !== 0) return primary * sign;
    return compareText(a.ip, b.ip) || a.port - b.port;
  });
}

const FLAG_LABELS: Record<string, string> = {
  D: "Pobieramy od tego peera",
  d: "Chcemy pobierać, peer nas dławi (choke)",
  U: "Wysyłamy do tego peera",
  u: "Peer chce pobierać, dławimy go (choke)",
  O: "Optymistyczne oddławienie (optimistic unchoke)",
  S: "Peer ignorowany (snubbed)",
  I: "Połączenie przychodzące",
  "?": "Handshake lub łączenie",
  X: "Znaleziony przez PEX",
  H: "Znaleziony przez DHT",
  E: "Połączenie szyfrowane",
  P: "Transport µTP",
};

/** Tooltip for a peer's flag letters, one line per letter. */
export function peerFlagsTitle(flags: string): string {
  return flags
    .split(" ")
    .filter(Boolean)
    .map((letter) => `${letter} — ${t(FLAG_LABELS[letter] ?? letter)}`)
    .join("\n");
}
