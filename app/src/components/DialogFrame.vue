<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";

const props = withDefaults(
  defineProps<{
    title: string;
    width?: number;
    height?: number;
    minWidth?: number;
    minHeight?: number;
  }>(),
  { width: 520, height: 520, minWidth: 360, minHeight: 260 },
);

const emit = defineEmits<{ (event: "close"): void }>();

const DIRECTIONS = ["n", "s", "e", "w", "ne", "nw", "se", "sw"] as const;
type Direction = (typeof DIRECTIONS)[number];

const MARGIN = 8;

function clamp(value: number, minimum: number, maximum: number): number {
  return Math.min(Math.max(minimum, value), Math.max(minimum, maximum));
}

const size = ref({
  width: Math.max(280, Math.min(props.width, window.innerWidth - MARGIN * 2)),
  height: Math.max(220, Math.min(props.height, window.innerHeight - MARGIN * 2)),
});
const position = ref({
  x: Math.max(MARGIN, Math.round((window.innerWidth - size.value.width) / 2)),
  y: Math.max(MARGIN, Math.round((window.innerHeight - size.value.height) / 2)),
});

const frameStyle = computed(() => ({
  left: `${position.value.x}px`,
  top: `${position.value.y}px`,
  width: `${size.value.width}px`,
  height: `${size.value.height}px`,
}));

let suppressOverlayClickUntil = 0;

function keepInViewport(): void {
  size.value.width = Math.min(size.value.width, window.innerWidth - MARGIN * 2);
  size.value.height = Math.min(size.value.height, window.innerHeight - MARGIN * 2);
  position.value.x = clamp(
    position.value.x,
    MARGIN,
    window.innerWidth - size.value.width - MARGIN,
  );
  position.value.y = clamp(
    position.value.y,
    MARGIN,
    window.innerHeight - size.value.height - MARGIN,
  );
}

watch(
  () => [props.width, props.height] as const,
  ([width, height]) => {
    // A dialog that changes step (add input -> file preview) should not keep
    // the old step's empty height. Manual resizing does not touch these props.
    size.value = {
      width: Math.max(280, Math.min(width, window.innerWidth - MARGIN * 2)),
      height: Math.max(220, Math.min(height, window.innerHeight - MARGIN * 2)),
    };
    keepInViewport();
  },
);

onMounted(() => window.addEventListener("resize", keepInViewport));
onUnmounted(() => {
  window.removeEventListener("resize", keepInViewport);
  document.body.classList.remove("dialog-dragging", "dialog-resizing");
});

function onOverlayClick(): void {
  if (performance.now() < suppressOverlayClickUntil) return;
  emit("close");
}

function startMove(event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  const handle = event.currentTarget as HTMLElement;
  const origin = { ...position.value };
  const startX = event.clientX;
  const startY = event.clientY;
  let moved = false;
  handle.setPointerCapture(event.pointerId);
  document.body.classList.add("dialog-dragging");

  const move = (moveEvent: PointerEvent): void => {
    if (moveEvent.pointerId !== event.pointerId) return;
    moved = true;
    position.value = {
      x: clamp(
        origin.x + moveEvent.clientX - startX,
        MARGIN,
        window.innerWidth - size.value.width - MARGIN,
      ),
      y: clamp(
        origin.y + moveEvent.clientY - startY,
        MARGIN,
        window.innerHeight - size.value.height - MARGIN,
      ),
    };
  };
  const finish = (): void => {
    handle.removeEventListener("pointermove", move);
    handle.removeEventListener("pointerup", finish);
    handle.removeEventListener("pointercancel", finish);
    document.body.classList.remove("dialog-dragging");
    if (moved) suppressOverlayClickUntil = performance.now() + 150;
  };

  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", finish);
  handle.addEventListener("pointercancel", finish);
}

function startResize(direction: Direction, event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  const handle = event.currentTarget as HTMLElement;
  const origin = { ...position.value, ...size.value };
  const startX = event.clientX;
  const startY = event.clientY;
  let moved = false;
  handle.setPointerCapture(event.pointerId);
  document.body.classList.add("dialog-resizing");

  const move = (moveEvent: PointerEvent): void => {
    if (moveEvent.pointerId !== event.pointerId) return;
    moved = true;
    const dx = moveEvent.clientX - startX;
    const dy = moveEvent.clientY - startY;
    const minimumWidth = Math.min(props.minWidth, window.innerWidth - MARGIN * 2);
    const minimumHeight = Math.min(props.minHeight, window.innerHeight - MARGIN * 2);
    let { x, y, width, height } = origin;

    if (direction.includes("e")) {
      width = clamp(
        origin.width + dx,
        minimumWidth,
        window.innerWidth - origin.x - MARGIN,
      );
    }
    if (direction.includes("s")) {
      height = clamp(
        origin.height + dy,
        minimumHeight,
        window.innerHeight - origin.y - MARGIN,
      );
    }
    if (direction.includes("w")) {
      width = clamp(
        origin.width - dx,
        minimumWidth,
        origin.x + origin.width - MARGIN,
      );
      x = origin.x + origin.width - width;
    }
    if (direction.includes("n")) {
      height = clamp(
        origin.height - dy,
        minimumHeight,
        origin.y + origin.height - MARGIN,
      );
      y = origin.y + origin.height - height;
    }

    size.value = { width, height };
    position.value = { x, y };
  };
  const finish = (): void => {
    handle.removeEventListener("pointermove", move);
    handle.removeEventListener("pointerup", finish);
    handle.removeEventListener("pointercancel", finish);
    document.body.classList.remove("dialog-resizing");
    if (moved) suppressOverlayClickUntil = performance.now() + 150;
  };

  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", finish);
  handle.addEventListener("pointercancel", finish);
}
</script>

<template>
  <div class="overlay" @click.self="onOverlayClick">
    <div
      class="dialog framed"
      role="dialog"
      aria-modal="true"
      :aria-label="title"
      :style="frameStyle"
      @keydown.esc="emit('close')"
    >
      <h2 class="dialog-title" @pointerdown="startMove">{{ title }}</h2>
      <div class="dialog-body">
        <slot />
      </div>
      <span
        v-for="direction in DIRECTIONS"
        :key="direction"
        :class="['dialog-resize', direction]"
        aria-hidden="true"
        @pointerdown.stop="startResize(direction, $event)"
      ></span>
    </div>
  </div>
</template>
