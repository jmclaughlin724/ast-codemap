import { onComponentPage, requiredAttribute } from "../shared/tab-fields.ts";

const COPIED_MS = 1600;
const ORIGINAL_LABELS = new WeakMap<HTMLElement, string>();
const COPY_TIMERS = new WeakMap<HTMLElement, number>();

async function copyCommand(button: HTMLElement): Promise<void> {
  const savedLabel = ORIGINAL_LABELS.get(button);
  const label = savedLabel ?? button.textContent.trim();
  if (savedLabel === undefined) {
    ORIGINAL_LABELS.set(button, label);
  }
  const activeTimer = COPY_TIMERS.get(button);
  if (activeTimer !== undefined) {
    window.clearTimeout(activeTimer);
  }
  const restore = (): void => {
    button.textContent = label;
    button.style.color = "";
    COPY_TIMERS.delete(button);
  };
  try {
    await navigator.clipboard.writeText(requiredAttribute(button, "data-co-footer-copy"));
  } catch (error: unknown) {
    button.textContent = "Copy failed";
    button.style.color = "";
    console.error("Footer copy failed", error);
    COPY_TIMERS.set(button, window.setTimeout(restore, COPIED_MS));
    return;
  }
  button.textContent = "Copied";
  button.style.color = "var(--brand-ink)";
  COPY_TIMERS.set(button, window.setTimeout(restore, COPIED_MS));
}

onComponentPage("[data-blume-footer]", (footer) => {
  footer.addEventListener("click", (event) => {
    const target = event.target;
    if (!(target instanceof Element)) {
      return;
    }
    const button = target.closest("[data-co-footer-copy]");
    if (!(button instanceof HTMLElement)) {
      return;
    }
    void copyCommand(button);
  });
});
