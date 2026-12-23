import { ref } from "vue";
import en from "./en.ts";

export type Lang = "pl" | "en";
const stored = typeof localStorage !== "undefined" ? localStorage.getItem("anova.lang") : null;
const detected: Lang = typeof navigator !== "undefined" && navigator.language.toLowerCase().startsWith("pl") ? "pl" : "en";
export const lang = ref<Lang>(stored === "pl" || stored === "en" ? stored : detected);

export function setLang(next: Lang): void {
  lang.value = next;
  if (typeof localStorage !== "undefined") localStorage.setItem("anova.lang", next);
}

/** Key is the Polish source text; fallback chain: chosen -> en -> pl -> key. */
export function t(key: string): string {
  if (lang.value === "pl") return key;
  const dict = en as Record<string, string>;
  if (dict[key]) return dict[key];
  const sep = key.indexOf(": ");
  if (sep > 0 && dict[key.slice(0, sep)]) return dict[key.slice(0, sep)] + key.slice(sep);
  // Backend messages with a suffix (e.g. "Przeniesiono dane do C:\\..."):
  // translate the longest known Polish prefix, keep the suffix as-is.
  let best = "";
  for (const candidate of Object.keys(dict)) {
    if (candidate.length > best.length && key.startsWith(candidate + " ")) best = candidate;
  }
  if (best) return dict[best] + key.slice(best.length);
  return key;
}
