import { onComponentPage } from "../shared/tab-fields.ts";

onComponentPage("video[data-cm-demo-video]", (video) => {
  if (!(video instanceof HTMLVideoElement)) {
    return;
  }
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const sync = (): void => {
    if (motion.matches) {
      video.pause();
    } else {
      void video.play().catch(() => {});
    }
  };
  motion.addEventListener("change", sync);
  document.addEventListener(
    "astro:before-swap",
    () => {
      motion.removeEventListener("change", sync);
    },
    { once: true },
  );
  sync();
});
