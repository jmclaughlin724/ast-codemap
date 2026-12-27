import {
  markSelected,
  nextTabForKey,
  onComponentPage,
  requiredAttribute,
  requiredElement,
} from "../shared/tab-fields.ts";

const COPIED_MS = 1800;

function promptText(root: HTMLElement, agentId: string): string {
  const template = requiredElement(root, `template[data-cm-prompt-text="${agentId}"]`);
  if (!(template instanceof HTMLTemplateElement)) {
    throw new TypeError(`[data-cm-prompt-text="${agentId}"] must be a <template>`);
  }
  return template.content.textContent;
}

onComponentPage("[data-cm-prompt-root]", (root) => {
  const uid = requiredAttribute(root, "data-cm-uid");
  const tabs = [...root.querySelectorAll("[data-cm-agent-tab]")];
  const firstTab = tabs[0];
  if (firstTab === undefined) {
    throw new Error("AgentSetupPrompt renders no agent tab");
  }
  const copyButton = requiredElement(root, "[data-cm-prompt-copy]");
  const copyLabel = requiredElement(root, "[data-cm-prompt-label]");
  const copyIcon = requiredElement(root, "[data-cm-prompt-icon-copy]");
  const checkIcon = requiredElement(root, "[data-cm-prompt-icon-check]");
  const activeIcon = requiredElement(root, "[data-cm-prompt-active-icon]");
  const summaryLabel = requiredElement(root, "[data-cm-prompt-summary-label]");
  const panel = requiredElement(root, "[data-cm-prompt-panel]");
  const termIcon = requiredElement(root, "[data-cm-prompt-term-icon]");
  const termFile = requiredElement(root, "[data-cm-prompt-file]");
  const termCopyButton = requiredElement(root, "[data-cm-prompt-term-copy]");
  const termCopyLabel = requiredElement(root, "[data-cm-prompt-term-copy-label]");
  const body = requiredElement(root, "[data-cm-prompt-body]");

  let activeTab = firstTab;
  let activeShortName = requiredAttribute(firstTab, "data-cm-short-name");
  let copyTimer = 0;
  let copySeq = 0;

  function resetCopyState(): void {
    window.clearTimeout(copyTimer);
    copyLabel.textContent = `Copy ${activeShortName} prompt`;
    copyIcon.classList.remove("hidden");
    checkIcon.classList.add("hidden");
    termCopyLabel.textContent = "Copy";
    termCopyButton.setAttribute("aria-label", `Copy ${activeShortName} prompt`);
  }

  function selectAgent(tab: Element, focusTab: boolean): void {
    copySeq += 1;
    activeTab = tab;
    activeShortName = requiredAttribute(tab, "data-cm-short-name");
    const agentId = requiredAttribute(tab, "data-cm-agent-tab");
    markSelected(root, "[data-cm-agent-tab]", "data-cm-agent-tab", agentId);
    if (focusTab && tab instanceof HTMLElement) {
      tab.focus();
    }
    const icon = requiredAttribute(tab, "data-cm-icon");
    activeIcon.setAttribute("src", icon);
    termIcon.setAttribute("src", icon);
    termFile.textContent = requiredAttribute(tab, "data-cm-file");
    summaryLabel.textContent = `View ${activeShortName} prompt text`;
    panel.setAttribute("aria-labelledby", `${uid}-tab-${agentId}`);
    body.textContent = promptText(root, agentId);
    resetCopyState();
  }

  async function copyPrompt(): Promise<void> {
    copySeq += 1;
    const seq = copySeq;
    const agentId = requiredAttribute(activeTab, "data-cm-agent-tab");
    const targetShortName = activeShortName;
    try {
      await navigator.clipboard.writeText(promptText(root, agentId));
    } catch (error: unknown) {
      if (seq !== copySeq) {
        return;
      }
      copyLabel.textContent = "Copy failed";
      termCopyLabel.textContent = "Copy failed";
      console.error("Setup prompt copy failed", error);
      window.clearTimeout(copyTimer);
      copyTimer = window.setTimeout(resetCopyState, COPIED_MS);
      return;
    }
    if (seq !== copySeq) {
      return;
    }
    copyLabel.textContent = `Copied ${targetShortName} prompt`;
    copyIcon.classList.add("hidden");
    checkIcon.classList.remove("hidden");
    termCopyLabel.textContent = "Copied";
    window.clearTimeout(copyTimer);
    copyTimer = window.setTimeout(resetCopyState, COPIED_MS);
  }

  for (const tab of tabs) {
    tab.addEventListener("click", () => {
      selectAgent(tab, false);
    });
    tab.addEventListener("keydown", (event) => {
      if (!(event instanceof KeyboardEvent)) {
        return;
      }
      const next = nextTabForKey(tabs, tab, event.key);
      if (next !== undefined) {
        event.preventDefault();
        selectAgent(next, true);
      }
    });
  }
  copyButton.addEventListener("click", () => {
    void copyPrompt();
  });
  termCopyButton.addEventListener("click", () => {
    void copyPrompt();
  });
});
