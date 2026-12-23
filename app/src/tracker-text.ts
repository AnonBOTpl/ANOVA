import { t } from "./i18n.ts";
import type { TrackerDto } from "./types";

/**
 * One announce URL per line. A blank line starts a new tier, matching the
 * format users know from qBittorrent and uTorrent.
 */
export function trackersToText(trackers: TrackerDto[]): string {
  const lines: string[] = [];
  let previousTier: number | null = null;
  for (const tracker of trackers) {
    if (previousTier !== null && tracker.tier !== previousTier && lines.length > 0) {
      lines.push("");
    }
    lines.push(tracker.url);
    previousTier = tracker.tier;
  }
  return lines.join("\n");
}

export interface ParsedTrackers {
  trackers: TrackerDto[];
  error: string | null;
}

/** Parses a pasted list; duplicate URLs are rejected instead of silently merged. */
export function textToTrackers(text: string): ParsedTrackers {
  const trackers: TrackerDto[] = [];
  const seen = new Set<string>();
  let tier = 0;
  let blankPending = false;

  for (const raw of text.split(/\r?\n/)) {
    const url = raw.trim();
    if (!url) {
      if (trackers.length > 0) blankPending = true;
      continue;
    }
    if (blankPending) {
      tier += 1;
      blankPending = false;
    }
    if (seen.has(url)) {
      return { trackers: [], error: `Tracker ${url} ${t("występuje więcej niż raz.")}` };
    }
    seen.add(url);
    trackers.push({ url, tier });
  }

  return { trackers, error: null };
}
