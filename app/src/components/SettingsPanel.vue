<script setup lang="ts">
import { t, lang, setLang } from "../i18n";
import { computed, onMounted, onUnmounted, ref } from "vue";
import DialogFrame from "./DialogFrame.vue";
import { THEMES, themeById, type ThemeId } from "../theme";
import { invoke } from "../ipc";
import { describeError } from "../format";
import type { SettingsDto } from "../types";
// Single source of truth for the version: bumped by scripts/set-version.ps1
// together with tauri.conf.json and Cargo.toml.
import { version } from "../../package.json";

const props = defineProps<{ settings: SettingsDto; theme: ThemeId }>();

const emit = defineEmits<{
  (event: "close"): void;
  (event: "theme", id: string): void;
  (event: "limits", limits: { downloadBps: number; uploadBps: number }): void;
  (event: "download-dir", path: string): void;
  (event: "categories", categories: SettingsDto["categories"]): void;
  (event: "close-to-tray", enabled: boolean): void;
  (event: "check-updates", enabled: boolean): void;
  (event: "ipfilter-path", path: string | null): void;
}>();

const downloadDir = ref(props.settings.downloadDir);
const downKiB = ref(String(Math.round(props.settings.limits.downloadBytesPerSec / 1024)));
const upKiB = ref(String(Math.round(props.settings.limits.uploadBytesPerSec / 1024)));

const current = computed(() => themeById(props.theme));

function applyLimits(): void {
  emit("limits", {
    downloadBps: Math.max(0, Math.round(Number(downKiB.value) * 1024)) || 0,
    uploadBps: Math.max(0, Math.round(Number(upKiB.value) * 1024)) || 0,
  });
}

async function browseDownloadDir(): Promise<void> {
  const picked = await invoke<string | null>("pick_directory", {
    start: downloadDir.value || null,
  }).catch(() => null);
  if (picked) downloadDir.value = picked;
}

const categories = ref(props.settings.categories.map((entry) => ({ ...entry })));
const newCategory = ref("");

function saveCategories(): void {
  emit("categories", categories.value.filter((entry) => entry.name.trim()));
}

function addCategory(): void {
  const name = newCategory.value.trim();
  if (!name || categories.value.some((entry) => entry.name === name)) return;
  categories.value.push({ name, dir: "" });
  newCategory.value = "";
  saveCategories();
}

function removeCategory(name: string): void {
  categories.value = categories.value.filter((entry) => entry.name !== name);
  saveCategories();
}

async function browseCategoryDir(entry: { dir: string }): Promise<void> {
  const picked = await invoke<string | null>("pick_directory", {
    start: entry.dir || null,
  }).catch(() => null);
  if (picked) {
    entry.dir = picked;
    saveCategories();
  }
}

function saveDownloadDir(): void {
  const path = downloadDir.value.trim();
  if (!path) return;
  emit("download-dir", path);
}

/* Banned peer IPs live in bans.txt, a plain text file the user edits
   by hand; Settings only opens it and shows how many addresses it
   holds. The count polls while the dialog is open, so an edit in the
   editor shows up here without reopening Settings. */
const bansCount = ref<number | null>(null);
const ipfilterCount = ref<number | null>(null);
const ipfilterPath = ref<string | null>(props.settings.ipfilterPath);
const bansError = ref<string | null>(null);
let bansTimer: number | null = null;

async function loadBansCount(): Promise<void> {
  try {
    bansCount.value = (await invoke<string[]>("list_bans")).length;
    ipfilterCount.value = await invoke<number>("ipfilter_count");
    bansError.value = null;
  } catch (error) {
    bansError.value = `${t("Nie udało się wczytać listy banów")}: ${describeError(error)}`;
  }
}

onMounted(() => {
  void loadBansCount();
  bansTimer = window.setInterval(() => void loadBansCount(), 2000);
});
onUnmounted(() => {
  if (bansTimer !== null) window.clearInterval(bansTimer);
});

async function pickIpfilterFile(): Promise<void> {
  const picked = await invoke<string | null>("pick_ipfilter_file", {
    start: ipfilterPath.value,
  }).catch(() => null);
  if (!picked) return;
  await applyIpfilterPath(picked);
}

async function applyIpfilterPath(path: string | null): Promise<void> {
  try {
    ipfilterCount.value = await invoke<number>("set_ipfilter_file", { path });
    ipfilterPath.value = path;
    emit("ipfilter-path", path);
    bansError.value = null;
  } catch (error) {
    bansError.value = `${t("Nie udało się wczytać ipfilter.dat")}: ${describeError(error)}`;
  }
}

async function openBansFile(): Promise<void> {
  try {
    await invoke("open_bans_file");
    bansError.value = null;
  } catch (error) {
    bansError.value = `${t("Nie udało się otworzyć listy banów")}: ${describeError(error)}`;
  }
}
</script>

<template>
  <DialogFrame
    :title="t('Ustawienia')"
    :width="920"
    :height="500"
    :min-width="420"
    :min-height="320"
    auto-height
    @close="emit('close')"
  >
    <div class="form settings-form">
      <div class="section section-wide">
        <h3>{{ t("Motyw") }}</h3>
        <div class="themes">
          <button
            v-for="entry in THEMES"
            :key="entry.id"
            type="button"
            class="theme"
            :aria-pressed="entry.id === theme"
            @click="emit('theme', entry.id)"
          >
            <span
              class="preview"
              :style="{ background: entry.tokens.bg, borderColor: entry.tokens.line }"
              aria-hidden="true"
            >
              <i :style="{ background: entry.tokens.panel }"></i>
              <i :style="{ background: entry.tokens.accent }"></i>
              <i :style="{ background: entry.tokens.text }"></i>
              <i :style="{ background: entry.tokens.warn }"></i>
            </span>
            <span class="theme-name">{{ t(entry.label) }}</span>
          </button>
        </div>
        <p class="hint">{{ t(current.note) }}</p>
      </div>

      <div class="section">
        <h3>{{ t("Limity sesji") }}</h3>
        <div class="fields">
          <label for="limit-down">{{ t("Pobieranie (KiB/s)") }}</label>
          <input id="limit-down" v-model="downKiB" type="number" min="0" step="16" />
          <label for="limit-up">{{ t("Wysyłanie (KiB/s)") }}</label>
          <input id="limit-up" v-model="upKiB" type="number" min="0" step="16" />
          <button type="button" @click="applyLimits">{{ t("Zastosuj") }}</button>
        </div>
        <p class="hint">{{ t("0 oznacza brak limitu. Limit dotyczy całej sesji.") }}</p>
      </div>

      <div class="section">
        <h3>{{ t("Katalog pobierania") }}</h3>
        <div class="fields">
          <input
            v-model="downloadDir"
            class="grow"
            placeholder="C:\\…"
            autocomplete="off"
            :aria-label="t('Katalog pobierania')"
          />
          <button type="button" @click="browseDownloadDir">{{ t("Przeglądaj…") }}</button>
          <button type="button" @click="saveDownloadDir">{{ t("Zapisz") }}</button>
        </div>
        <p class="hint">{{ t("Nowe zadania trafiają tutaj; istniejące zachowują zapisaną ścieżkę.") }}</p>
      </div>

      <div class="section">
        <h3>{{ t("Zasobnik systemowy") }}</h3>
        <label class="check">
          <input
            type="checkbox"
            :checked="settings.closeToTray"
            @change="emit('close-to-tray', ($event.target as HTMLInputElement).checked)"
          />
          {{ t("Zamknięcie okna chowa ANOVA do zasobnika") }}
        </label>
        <p class="hint">{{ t("Transfery działają dalej w tle. Wyjście z aplikacji: menu ikony w zasobniku.") }}</p>
        <label class="check">
          <input
            type="checkbox"
            :checked="settings.checkUpdates"
            @change="emit('check-updates', ($event.target as HTMLInputElement).checked)"
          />
          {{ t("Sprawdzaj aktualizacje") }}
        </label>
        <p class="hint">{{ t("Przy starcie ANOVA pyta GitHub o najnowszą wersję. Nic nie pobiera sama.") }}</p>
      </div>

      <div class="section">
        <h3>{{ t("Język") }} / Language</h3>
        <select :value="lang" @change="setLang(($event.target as HTMLSelectElement).value as 'pl' | 'en')">
          <option value="pl">{{ t("Polski") }}</option>
          <option value="en">English</option>
        </select>
      </div>
      <div class="section">
        <h3>{{ t("Zbanowane adresy IP") }}</h3>
        <div style="display:flex;gap:6px;align-items:center">
          <button type="button" @click="openBansFile">{{ t("Otwórz listę banów") }}</button>
          <span v-if="bansCount !== null" class="hint">
            {{ t("Zbanowanych adresów") }}: {{ bansCount }}
          </span>
        </div>
        <div style="display:flex;gap:6px;align-items:center">
          <button type="button" @click="pickIpfilterFile">
            {{ t("Wybierz plik ipfilter.dat") }}
          </button>
          <button v-if="ipfilterPath" type="button" @click="applyIpfilterPath(null)">
            {{ t("Wyczyść") }}
          </button>
          <span v-if="ipfilterPath && ipfilterCount !== null" class="hint">
            {{ t("Reguł ipfilter") }}: {{ ipfilterCount }}
          </span>
        </div>
        <p v-if="ipfilterPath" class="hint ban-path" :title="ipfilterPath">{{ ipfilterPath }}</p>
        <p v-if="bansError" class="ban-error">{{ bansError }}</p>
        <p class="hint">
          {{
            t(
              "Lista banów to plik tekstowy bans.txt: jedno IP na linię, komentarze po #. Zmiany działają bez restartu, a odbanowanie to usunięcie linii. Prawy klik na uczestniku dopisuje jego IP.",
            )
          }}
        </p>
        <p class="hint">
          {{
            t(
              "Plik ipfilter.dat (format eMule, jak w qBittorrent) dokłada zakresy adresów do tego samego filtra; poziom poniżej 127 blokuje.",
            )
          }}
        </p>
      </div>
      <div class="section section-wide">
        <h3>{{ t("Kategorie") }}</h3>
        <div v-for="entry in categories" :key="entry.name" style="display:flex;gap:6px;align-items:center">
          <span style="min-width:90px">{{ t(entry.name) }}</span>
          <input v-model="entry.dir" class="grow" :placeholder="t('Katalog kategorii (opcjonalnie)')" @change="saveCategories" />
          <button type="button" @click="browseCategoryDir(entry)">{{ t("Przeglądaj…") }}</button>
          <button type="button" @click="removeCategory(entry.name)">{{ t("Usuń") }}</button>
        </div>
        <div style="display:flex;gap:6px;align-items:center">
          <input v-model="newCategory" class="grow" :placeholder="t('Nowa kategoria')" @keyup.enter="addCategory" />
          <button type="button" @click="addCategory">{{ t("Dodaj") }}</button>
        </div>
        <span class="version-note">ANOVA {{ version }}</span>
        <button type="button" @click="emit('close')">{{ t("Zamknij") }}</button>
      </div>
    </div>
  </DialogFrame>
</template>
