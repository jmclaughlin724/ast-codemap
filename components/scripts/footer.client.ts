/** Browser script of `Footer.astro`: copies a footer command to the clipboard. */

import { onComponentPage, requiredAttribute } from "./tab-fields.ts";

const COPIED_MS = 1600;

async function copyCommand(button: HTMLElement): Promise<void> {
  const label = button.textContent;
  try {
    await navigator.clipboard.writeText(requiredAttribute(button, "data-co-footer-copy"));
  } catch (error: unknown) {
    button.textContent = "Copy failed";
    console.error("Footer copy failed", error);
    return;
  }
  button.textContent = "Copied";
  button.style.color = "var(--brand-ink)";
  window.setTimeout(() => {
    button.textContent = label;
    button.style.color = "";
  }, COPIED_MS);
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
