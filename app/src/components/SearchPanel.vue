<script setup lang="ts">
import { t } from "../i18n";
import { ref } from "vue";
import type { SearchResultDto } from "../types";

const emit = defineEmits<{
  (event: "back"): void;
}>();

const query = ref("");
/** Filled by the search sources in a later portion; empty for now. */
const results = ref<SearchResultDto[]>([]);
const searched = ref(false);

function submit(): void {
  // No source is wired yet: the view, the query field and the empty state
  // land first so the layout can be judged before any network code.
  searched.value = true;
  results.value = [];
}
</script>

<template>
  <section class="search-view" :aria-label="t('Wyszukiwarka torrentów')">
    <div class="search-head">
      <button type="button" @click="emit('back')">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M10 3L5 8l5 5" /></svg>{{ t("Zadania") }}
      </button>
      <form class="search-form" @submit.prevent="submit">
        <input
          v-model="query"
          class="search-query"
          type="search"
          :placeholder="t('Szukaj torrentów…')"
          :aria-label="t('Szukaj torrentów')"
          autocomplete="off"
        />
        <button type="submit" class="primary">
          <svg viewBox="0 0 16 16" aria-hidden="true">
            <circle cx="7" cy="7" r="4.5" />
            <path d="M10.5 10.5L14 14" />
          </svg>{{ t("Szukaj") }}
        </button>
      </form>
    </div>
    <div class="search-results">
      <p v-if="!searched" class="search-empty">
        {{ t("Wpisz zapytanie, aby przeszukać źródła.") }}
      </p>
      <p v-else-if="results.length === 0" class="search-empty">
        {{ t("Brak wyników.") }}
      </p>
    </div>
  </section>
</template>
