<script setup lang="ts">
import { t, lang, setLang } from "../i18n";
import { computed, ref } from "vue";
import DialogFrame from "./DialogFrame.vue";
import { THEMES, themeById, type ThemeId } from "../theme";
import { invoke } from "../ipc";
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
  (event: "search-enabled", enabled: boolean): void;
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
</script>

<template>
  <DialogFrame
    :title="t('Ustawienia')"
    :width="660"
    :height="500"
    :min-width="420"
    :min-height="320"
    auto-height
    @close="emit('close')"
  >
    <div class="form">
      <div class="section">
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
        <h3>{{ t("Wyszukiwarka torrentów") }}</h3>
        <label class="check">
          <input
            type="checkbox"
            :checked="settings.searchEnabled"
            @change="emit('search-enabled', ($event.target as HTMLInputElement).checked)"
          />
          {{ t("Włącz wyszukiwarkę torrentów") }}
        </label>
        <p class="hint">{{ t("Zapytania trafiają do zewnętrznych źródeł (Knaben, własny Torznab), które widzą treść zapytania i Twój adres IP. Przy pierwszym włączeniu ANOVA pokaże komunikat o prywatności.") }}</p>
      </div>

      <div class="dialog-actions">
      </div>
      <div class="section">
        <h3>{{ t("Język") }} / Language</h3>
        <select :value="lang" @change="setLang(($event.target as HTMLSelectElement).value as 'pl' | 'en')">
          <option value="pl">{{ t("Polski") }}</option>
          <option value="en">English</option>
        </select>
      </div>
      <div class="section">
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
