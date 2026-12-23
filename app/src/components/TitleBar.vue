<script setup lang="ts">
import { t } from "../i18n";
import { onMounted, onUnmounted, ref } from "vue";
import { currentWindow, hasTauri } from "../ipc";
import { version } from "../../package.json";

const available = hasTauri();
const maximized = ref(false);
let unlisten: (() => void) | undefined;

async function refresh(): Promise<void> {
  if (!available) return;
  try {
    maximized.value = await currentWindow().isMaximized();
  } catch {
    // The window may already be closing; the icon just keeps its last state.
  }
}

onMounted(async () => {
  if (!available) return;
  await refresh();
  try {
    unlisten = await currentWindow().onResized(refresh);
  } catch {
    // A missing listener only means the icon can lag behind a resize.
  }
});

onUnmounted(() => {
  unlisten?.();
});

async function minimize(): Promise<void> {
  if (available) await currentWindow().minimize();
}

async function toggleMaximize(): Promise<void> {
  if (!available) return;
  await currentWindow().toggleMaximize();
  await refresh();
}

/** Closing the window is what stops the engine: the shell shuts it down on exit. */
async function close(): Promise<void> {
  if (available) await currentWindow().close();
}
</script>

<template>
  <header class="titlebar">
    <div class="titlebar-drag" data-tauri-drag-region aria-hidden="true"></div>
    <div class="brand">
      <svg class="mark" viewBox="0 0 64 64" aria-hidden="true">
        <g fill="none" stroke-linecap="round">
          <path d="M14.1 25.5 A19 19 0 0 1 49.9 25.5" stroke="var(--accent)" stroke-width="7" />
          <path d="M49.9 38.5 A19 19 0 0 1 14.1 38.5" stroke="var(--down)" stroke-width="7" />
          <path d="M23.6 24.9 A11 11 0 0 1 40.4 24.9" stroke="var(--down)" stroke-width="5" />
          <path d="M40.4 39.1 A11 11 0 0 1 23.6 39.1" stroke="var(--accent)" stroke-width="5" />
        </g>
        <circle cx="32" cy="32" r="5.5" fill="var(--accent)" />
      </svg>
      <span class="wordmark">ANOVA</span>
      <span class="brand-version">{{ version }}</span>
    </div>
    <div class="caption">
      <button
        type="button"
        class="caption-button"
        :title="t('Minimalizuj')"
        :aria-label="t('Minimalizuj')"
        :disabled="!available"
        @click="minimize"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0 5.5h10" stroke="currentColor" stroke-width="1" />
        </svg>
      </button>
      <button
        type="button"
        class="caption-button"
        :title="maximized ? t('Przywróć') : t('Maksymalizuj')"
        :aria-label="maximized ? t('Przywróć') : t('Maksymalizuj')"
        :disabled="!available"
        @click="toggleMaximize"
      >
        <svg v-if="!maximized" width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <rect x="0.5" y="0.5" width="9" height="9" fill="none" stroke="currentColor" />
        </svg>
        <svg v-else width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <rect x="0.5" y="2.5" width="7" height="7" fill="none" stroke="currentColor" />
          <path d="M2.5 2.5V0.5h7v7h-2" fill="none" stroke="currentColor" />
        </svg>
      </button>
      <button
        type="button"
        class="caption-button close"
        :title="t('Zamknij')"
        :aria-label="t('Zamknij')"
        :disabled="!available"
        @click="close"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0 0l10 10M10 0L0 10" stroke="currentColor" stroke-width="1" />
        </svg>
      </button>
    </div>
  </header>
</template>
