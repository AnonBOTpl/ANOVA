// Theme palettes. The ids are exactly the values the shell accepts in
// `settings.json`, so this list and `THEMES` in `src-tauri/src/lib.rs` must
// stay in step; anything else is rejected by `set_theme`.
//
// Tokens are applied as CSS custom properties on <html>. The values in
// `styles.css` are only the Grafit fallback for the moment before the first
// script run.
//
// Colour roles (design plan, app/design/PLAN-WDROZENIA.md): `accent` is the
// single primary-action/selection colour, `down` and `up` belong to the two
// transfer directions, `ok`/`warn`/`bad` to task state. Colour carries
// meaning, not decoration, so every palette fills the same roles.

export interface ThemeTokens {
  bg: string;
  menu: string;
  tool: string;
  panel: string;
  head: string;
  line: string;
  line2: string;
  text: string;
  dim: string;
  accent: string;
  /** Text/icon colour on a filled `accent` surface. */
  onAccent: string;
  sel: string;
  track: string;
  tline: string;
  down: string;
  up: string;
  ok: string;
  warn: string;
  bad: string;
}

const PALETTES = [
  {
    id: "grafit",
    label: "Grafit bursztynowy",
    note: "Domyślny wygląd ANOVA: ciepły grafit, bursztynowy akcent supernowej, cyjan pobierania i fiolet wysyłania.",
    tokens: {
      bg: "#191a1f",
      menu: "#202128",
      tool: "#24262e",
      panel: "#1d1f25",
      head: "#22242c",
      line: "#343842",
      line2: "#282a32",
      text: "#e8e6e1",
      dim: "#9a9da6",
      accent: "#f0a848",
      onAccent: "#221806",
      sel: "#33302a",
      track: "#2c2f37",
      tline: "#343842",
      down: "#4cc3d9",
      up: "#a78bfa",
      ok: "#7fb069",
      warn: "#d9b45b",
      bad: "#e07a6b",
    },
  },
  {
    id: "nocny-blekit",
    label: "Nocny błękit",
    note: "Chłodny, niebieskawy slate. Najspokojniejszy wieczorem; akcent jest o pół tonu żywszy, żeby zaznaczenie wiersza było widoczne.",
    tokens: {
      bg: "#191e26",
      menu: "#1f252e",
      tool: "#222932",
      panel: "#161a21",
      head: "#252c37",
      line: "#333b47",
      line2: "#252b34",
      text: "#cdd5e0",
      dim: "#8a94a3",
      accent: "#5f93bd",
      onAccent: "#0e1620",
      sel: "#263f57",
      track: "#242a33",
      tline: "#39424f",
      down: "#56b6c9",
      up: "#9a8fd0",
      ok: "#6f9f83",
      warn: "#c4a05a",
      bad: "#c8766e",
    },
  },
  {
    id: "miedz",
    label: "Węgiel i miedź",
    note: "Ciepły, brunatny. Ostrzeżenie jest celowo bardziej żółte niż akcent, bo oba tony są z tej samej rodziny i inaczej zlewałyby się w jednym wierszu.",
    tokens: {
      bg: "#1c1815",
      menu: "#231e1a",
      tool: "#27211d",
      panel: "#191513",
      head: "#2b2420",
      line: "#3b332c",
      line2: "#2c2621",
      text: "#ded5ca",
      dim: "#9c9186",
      accent: "#c08a55",
      onAccent: "#241407",
      sel: "#4a3728",
      track: "#2a2420",
      tline: "#40372f",
      down: "#5fb3b8",
      up: "#b08fc7",
      ok: "#8fa06a",
      warn: "#dcb85a",
      bad: "#c86f62",
    },
  },
  {
    id: "oliwka",
    label: "Ciemna oliwka",
    note: "Wojskowy zielono-szary. „Gotowe” jest jaśniejsze i chłodniejsze od oliwkowego akcentu, żeby stan nie mylił się z zaznaczeniem.",
    tokens: {
      bg: "#1a1d18",
      menu: "#20241e",
      tool: "#242821",
      panel: "#171a15",
      head: "#272c24",
      line: "#373d32",
      line2: "#282d25",
      text: "#d6d9cd",
      dim: "#979c8d",
      accent: "#95a862",
      onAccent: "#171c0c",
      sel: "#3a4530",
      track: "#262a22",
      tline: "#3b4136",
      down: "#5db3b0",
      up: "#a795c9",
      ok: "#79c47f",
      warn: "#c7a154",
      bad: "#c47063",
    },
  },
  {
    id: "monochrom",
    label: "Monochrom",
    note: "Bez kolorowego akcentu: tylko jasność, a czerwień wyłącznie dla błędu. Najspokojniejszy wariant, ale najtrudniej odróżnić pobieranie od gotowego.",
    tokens: {
      bg: "#1a1a1a",
      menu: "#202020",
      tool: "#242424",
      panel: "#161616",
      head: "#282828",
      line: "#383838",
      line2: "#262626",
      text: "#dcdcdc",
      dim: "#8f8f8f",
      accent: "#b8b8b8",
      onAccent: "#161616",
      sel: "#3a3a3a",
      track: "#282828",
      tline: "#3a3a3a",
      down: "#c8c8c8",
      up: "#909090",
      ok: "#a8b0a8",
      warn: "#c2b48c",
      bad: "#cf6f66",
    },
  },
  {
    id: "jasny",
    label: "Jasny",
    note: "Klasyczny jasny menedżer z bursztynowym akcentem. Jedyny wariant, w którym systemowe kontrolki przełączają się na tryb jasny.",
    tokens: {
      bg: "#f2f0ec",
      menu: "#ebe8e2",
      tool: "#f7f5f1",
      panel: "#ffffff",
      head: "#eeeae3",
      line: "#cfc9bd",
      line2: "#e6e1d6",
      text: "#211d16",
      dim: "#5f594e",
      accent: "#b96f14",
      onAccent: "#fff8ee",
      sel: "#f3e2c7",
      track: "#e3ded2",
      tline: "#c9c2b2",
      down: "#0e7c9c",
      up: "#6d4fc2",
      ok: "#2f7a45",
      warn: "#96690f",
      bad: "#a61b1b",
    },
  },
  {
    id: "grafit-fiolet",
    label: "Grafit z fioletem",
    note: "Grafit z fioletem jako akcentem; pobieranie zostaje cyjanowe, żeby kierunki transferu nie myliły się z zaznaczeniem.",
    tokens: {
      bg: "#1b1b20",
      menu: "#22222a",
      tool: "#26262f",
      panel: "#1d1d24",
      head: "#24242e",
      line: "#373743",
      line2: "#2a2a33",
      text: "#e2e0ea",
      dim: "#9c99a8",
      accent: "#bd93f9",
      onAccent: "#221236",
      sel: "#342c4d",
      track: "#2c2c37",
      tline: "#3d3d4a",
      down: "#4cc3d9",
      up: "#e08fd0",
      ok: "#78a87f",
      warn: "#d9b45b",
      bad: "#e07a6b",
    },
  },
  {
    id: "dracula",
    label: "Dracula",
    note: "Paleta z motywu qBittorrenta: tło #282a36, linia #44475a, tekst #f8f8f2, akcent #bd93f9. Wyciszony tekst jest rozjaśniony względem oryginału, bo #6272a4 nie mieści się w kontraście przy 11 px.",
    tokens: {
      bg: "#282a36",
      menu: "#21222c",
      tool: "#21222c",
      panel: "#282a36",
      head: "#343746",
      line: "#44475a",
      line2: "#303240",
      text: "#f8f8f2",
      dim: "#8b95ba",
      accent: "#bd93f9",
      onAccent: "#282a36",
      sel: "#44475a",
      track: "#21222c",
      tline: "#44475a",
      down: "#8be9fd",
      up: "#ff79c6",
      ok: "#50fa7b",
      warn: "#ffb86c",
      bad: "#ff5555",
    },
  },
] as const;

export type Theme = (typeof PALETTES)[number];
export type ThemeId = Theme["id"];

export const THEMES: readonly Theme[] = PALETTES;
export const DEFAULT_THEME: ThemeId = "grafit";

const STORAGE_KEY = "anova.theme";

/** Unknown ids resolve to the default instead of leaving the window unstyled. */
export function themeById(id: string): Theme {
  return PALETTES.find((entry) => entry.id === id) ?? PALETTES[0];
}

/** Writes the palette onto <html> and returns the id that is now in force. */
export function applyTheme(id: string): ThemeId {
  const theme = themeById(id);
  const root = document.documentElement;
  for (const [name, value] of Object.entries(theme.tokens)) {
    // Token keys are camelCase (`onAccent`); CSS variables stay kebab-case.
    const variable = name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
    root.style.setProperty(`--${variable}`, value);
  }
  root.dataset.theme = theme.id;
  root.style.colorScheme = theme.id === "jasny" ? "light" : "dark";
  return theme.id;
}

/** Applied before the shell answers, so the window opens without a colour flash. */
export function cachedTheme(): ThemeId {
  let stored: string | null = null;
  try {
    stored = window.localStorage.getItem(STORAGE_KEY);
  } catch {
    // A locked-down WebView storage must not stop the window.
  }
  return applyTheme(stored ?? DEFAULT_THEME);
}

export function cacheTheme(id: ThemeId): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, id);
  } catch {
    // The settings file is the source of truth; the cache is only a shortcut.
  }
}
