<script setup lang="ts">
import { t } from "../i18n";
import { computed, onMounted, onUnmounted, ref } from "vue";
import DialogFrame from "./DialogFrame.vue";
import { textToTrackers, trackersToText } from "../tracker-text";
import type { TrackerDto } from "../types";

const props = defineProps<{ trackers: TrackerDto[] }>();
const emit = defineEmits<{
  (event: "close"): void;
  (event: "save", trackers: TrackerDto[]): void;
}>();

const text = ref(trackersToText(props.trackers));
const parsed = computed(() => textToTrackers(text.value));

/** Escape closes only this modal; the details or add dialog underneath stays open. */
function onKeydown(event: KeyboardEvent): void {
  if (event.key !== "Escape") return;
  event.stopPropagation();
  emit("close");
}

onMounted(() => window.addEventListener("keydown", onKeydown, true));
onUnmounted(() => window.removeEventListener("keydown", onKeydown, true));

function save(): void {
  if (parsed.value.error) return;
  emit("save", parsed.value.trackers);
}
</script>

<template>
  <Teleport to="body">
    <DialogFrame
      :title="t('Trackery zadania')"
      :width="620"
      :height="520"
      :min-width="420"
      :min-height="320"
      @close="emit('close')"
    >
      <form class="tracker-editor" @submit.prevent="save">
        <p class="hint">
          {{ t("Jeden announce URL w linii. Pusta linia rozpoczyna kolejną warstwę (tier). Możesz wkleić całą listę naraz.") }}
        </p>
        <textarea
          v-model="text"
          class="tracker-editor-text"
          spellcheck="false"
          autocomplete="off"
          :aria-label="t('Lista trackerów')"
          placeholder="udp://tracker.example:6969/announce&#10;https://tracker.example/announce"
        ></textarea>
        <p v-if="parsed.error" class="pick-error">{{ parsed.error }}</p>
        <p v-else class="hint">
          {{ parsed.trackers.length }} {{ t("trackerów") }} · {{ t("pusty tekst usuwa wszystkie wpisy.") }}
        </p>
        <div class="dialog-actions">
          <button type="button" @click="emit('close')">{{ t("Anuluj") }}</button>
          <button type="submit" class="primary" :disabled="parsed.error !== null">{{ t("Zapisz") }}</button>
        </div>
      </form>
    </DialogFrame>
  </Teleport>
</template>
