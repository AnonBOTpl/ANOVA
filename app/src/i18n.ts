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
  return (en as Record<string, string>)[key] ?? key;
}
