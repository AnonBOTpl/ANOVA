/** Update check against GitHub Releases. Any failure is silence. */

export function parseVersion(value: string): number[] | null {
  const match = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(value.trim());
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

/** True when `latest` is a strictly newer x.y.z than `current`. */
export function isNewerVersion(latest: string, current: string): boolean {
  const a = parseVersion(latest);
  const b = parseVersion(current);
  if (!a || !b) return false;
  for (let i = 0; i < 3; i += 1) {
    if (a[i] !== b[i]) return a[i] > b[i];
  }
  return false;
}

/**
 * The newest release version ("0.12.0") when it beats `current`, else null.
 * Network errors, rate limits and odd payloads all read as "no update".
 */
export async function fetchNewerVersion(current: string): Promise<string | null> {
  try {
    const response = await fetch(
      "https://api.github.com/repos/AnonBOTpl/ANOVA/releases/latest",
      { headers: { Accept: "application/vnd.github+json" } },
    );
    if (!response.ok) return null;
    const data = (await response.json()) as { tag_name?: unknown };
    if (typeof data.tag_name !== "string") return null;
    const latest = data.tag_name.replace(/^v/, "");
    return isNewerVersion(latest, current) ? latest : null;
  } catch {
    return null;
  }
}
