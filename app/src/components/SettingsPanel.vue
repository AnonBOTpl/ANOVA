<script setup lang="ts">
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

function saveDownloadDir(): void {
  const path = downloadDir.value.trim();
  if (!path) return;
  emit("download-dir", path);
}
</script>

<template>
  <DialogFrame
    title="Ustawienia"
    :width="660"
    :height="500"
    :min-width="420"
    :min-height="320"
    auto-height
    @close="emit('close')"
  >
    <div class="form">
      <div class="section">
        <h3>Motyw</h3>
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
            <span class="theme-name">{{ entry.label }}</span>
          </button>
        </div>
        <p class="hint">{{ current.note }}</p>
      </div>

      <div class="section">
        <h3>Limity sesji</h3>
        <div class="fields">
          <label for="limit-down">Pobieranie (KiB/s)</label>
          <input id="limit-down" v-model="downKiB" type="number" min="0" step="16" />
          <label for="limit-up">Wysyłanie (KiB/s)</label>
          <input id="limit-up" v-model="upKiB" type="number" min="0" step="16" />
          <button type="button" @click="applyLimits">Zastosuj</button>
        </div>
        <p class="hint">0 oznacza brak limitu. Limit dotyczy całej sesji.</p>
      </div>

      <div class="section">
        <h3>Katalog pobierania</h3>
        <div class="fields">
          <input
            v-model="downloadDir"
            class="grow"
            placeholder="C:\\…"
            autocomplete="off"
            aria-label="Katalog pobierania"
          />
          <button type="button" @click="browseDownloadDir">Przeglądaj…</button>
          <button type="button" @click="saveDownloadDir">Zapisz</button>
        </div>
        <p class="hint">
          Nowe zadania trafiają tutaj; istniejące zachowują zapisaną ścieżkę.
        </p>
      </div>

      <div class="dialog-actions">
        <span class="version-note">ANOVA {{ version }}</span>
        <button type="button" @click="emit('close')">Zamknij</button>
      </div>
    </div>
  </DialogFrame>
</template>
