import { t } from "./i18n.ts";
import type { TrackerState, TrackerStatusDto } from "./types";

/** One row of the Trackers tab: a configured tracker joined with its
 * alert status. `tier` is null for a status whose tracker is not in the
 * configured list (source trackers before an edit). */
export interface TrackerRow {
  url: string;
  tier: number | null;
  status: TrackerStatusDto | null;
}

/** Working trackers first, dead ones last: the list answers "does this
 * torrent have anywhere to announce" at a glance. */
const STATE_RANK: Record<TrackerState, number> = {
  working: 0,
  warning: 1,
  unknown: 2,
  error: 3,
};

export function trackerStateRank(state: TrackerState | null | undefined): number {
  return STATE_RANK[state ?? "unknown"];
}

/**
 * Sorts by state, then tier, then URL. The keys never include numbers
 * that change every snapshot (peers, updatedAt), so rows only move when
 * a state actually changes.
 */
export function sortTrackerRows(rows: TrackerRow[]): TrackerRow[] {
  return [...rows].sort((a, b) => {
    const rank = trackerStateRank(a.status?.state) - trackerStateRank(b.status?.state);
    if (rank !== 0) return rank;
    const tier = (a.tier ?? Number.MAX_SAFE_INTEGER) - (b.tier ?? Number.MAX_SAFE_INTEGER);
    if (tier !== 0) return tier;
    return a.url.localeCompare(b.url);
  });
}

/** Polish plural for the remove menu: 1 tracker, 3 trackery, 12 trackerów. */
export function trackerCountLabel(count: number): string {
  if (count === 1) return "1 tracker";
  const last = count % 10;
  const lastTwo = count % 100;
  if (last >= 2 && last <= 4 && (lastTwo < 12 || lastTwo > 14)) {
    return `${count} ${t("trackery")}`;
  }
  return `${count} ${t("trackerów")}`;
}
