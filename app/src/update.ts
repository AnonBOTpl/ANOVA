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

/**
 * True when the "what's new" banner should show: a previous version was
 * recorded and the running one is strictly newer. A first start (nothing
 * recorded) and a downgrade both stay silent.
 */
export function shouldShowChangelog(lastSeen: string | null, current: string): boolean {
  if (!lastSeen) return false;
  return isNewerVersion(current, lastSeen);
}

/**
 * Release notes (markdown body) for `version`, or null on any failure;
 * the caller then falls back to a link to the release page.
 */
export async function fetchReleaseNotes(version: string): Promise<string | null> {
  try {
    const response = await fetch(
      `https://api.github.com/repos/AnonBOTpl/ANOVA/releases/tags/v${version}`,
      { headers: { Accept: "application/vnd.github+json" } },
    );
    if (!response.ok) return null;
    const data = (await response.json()) as { body?: unknown };
    return typeof data.body === "string" && data.body.trim() ? data.body : null;
  } catch {
    return null;
  }
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/** Inline markdown: code, bold, links. Input is already HTML-escaped. */
function inlineMarkdown(text: string): string {
  return text
    .replace(/`([^`]+)`/g, "<code>$1</code>")
    .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
    .replace(
      /\[([^\]]+)\]\((https:\/\/[^)\s]+)\)/g,
      '<a href="$2" data-external="$2">$1</a>',
    );
}

/**
 * Minimal markdown for release notes: headings, bullet lists, paragraphs,
 * bold, code and links. Everything is escaped first, so note text can
 * never inject markup; links carry `data-external` for the click handler
 * that opens them in the browser instead of navigating the app window.
 */
export function renderMarkdownLite(markdown: string): string {
  const out: string[] = [];
  let inList = false;
  const closeList = () => {
    if (inList) {
      out.push("</ul>");
      inList = false;
    }
  };
  for (const rawLine of markdown.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) {
      closeList();
      continue;
    }
    const heading = /^(#{1,4})\s+(.*)$/.exec(line);
    if (heading) {
      closeList();
      const level = Math.min(heading[1].length + 2, 6);
      out.push(`<h${level}>${inlineMarkdown(escapeHtml(heading[2]))}</h${level}>`);
      continue;
    }
    const bullet = /^[-*]\s+(.*)$/.exec(line);
    if (bullet) {
      if (!inList) {
        out.push("<ul>");
        inList = true;
      }
      out.push(`<li>${inlineMarkdown(escapeHtml(bullet[1]))}</li>`);
      continue;
    }
    closeList();
    out.push(`<p>${inlineMarkdown(escapeHtml(line))}</p>`);
  }
  closeList();
  return out.join("\n");
}
