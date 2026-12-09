/**
 * Browser script of `AgentSetupPrompt.astro`: the agent tabs and the copy buttons. Each tab
 * carries its agent's fields in `data-cm-*` attributes and its prompt in a `<template>`, all
 * rendered at build time.
 */

import { requiredAttribute, requiredElement } from "./tab-fields.ts";

const COPIED_MS = 1800;

function promptText(root: HTMLElement, agentId: string): string {
  const template = requiredElement(root, `template[data-cm-prompt-text="${agentId}"]`);
  if (!(template instanceof HTMLTemplateElement)) {
    throw new TypeError(`[data-cm-prompt-text="${agentId}"] must be a <template>`);
  }
  return template.content.textContent;
}

function bindPrompt(root: HTMLElement): void {
  if (root.dataset["cmPromptReady"] === "1") {
    return;
  }
  root.dataset["cmPromptReady"] = "1";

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
  let copyTimer = 0;

  const shortName = (): string => requiredAttribute(activeTab, "data-cm-short-name");

  function resetCopyState(): void {
    window.clearTimeout(copyTimer);
    copyLabel.textContent = `Copy ${shortName()} prompt`;
    copyButton.setAttribute("aria-label", `Copy ${shortName()} setup prompt`);
    copyIcon.classList.remove("hidden");
    checkIcon.classList.add("hidden");
    termCopyLabel.textContent = "Copy";
    termCopyButton.setAttribute("aria-label", `Copy ${shortName()} setup prompt`);
  }

  function selectAgent(tab: Element, focusTab: boolean): void {
    activeTab = tab;
    const agentId = requiredAttribute(tab, "data-cm-agent-tab");
    for (const candidate of tabs) {
      const selected = candidate === tab;
      candidate.setAttribute("aria-selected", String(selected));
      candidate.setAttribute("tabindex", selected ? "0" : "-1");
    }
    if (focusTab && tab instanceof HTMLElement) {
      tab.focus();
    }
    const icon = requiredAttribute(tab, "data-cm-icon");
    activeIcon.setAttribute("src", icon);
    termIcon.setAttribute("src", icon);
    termFile.textContent = requiredAttribute(tab, "data-cm-file");
    summaryLabel.textContent = `View ${shortName()} prompt text`;
    panel.setAttribute("aria-labelledby", `${uid}-tab-${agentId}`);
    body.textContent = promptText(root, agentId);
    resetCopyState();
  }

  async function copyPrompt(): Promise<void> {
    const agentId = requiredAttribute(activeTab, "data-cm-agent-tab");
    try {
      await navigator.clipboard.writeText(promptText(root, agentId));
    } catch (error: unknown) {
      copyLabel.textContent = "Copy failed";
      console.error("Setup prompt copy failed", error);
      return;
    }
    copyLabel.textContent = `Copied ${shortName()} prompt`;
    copyIcon.classList.add("hidden");
    checkIcon.classList.remove("hidden");
    termCopyLabel.textContent = "Copied";
    window.clearTimeout(copyTimer);
    copyTimer = window.setTimeout(resetCopyState, COPIED_MS);
  }

  tabs.forEach((tab, index) => {
    tab.addEventListener("click", () => {
      selectAgent(tab, false);
    });
    tab.addEventListener("keydown", (event) => {
      if (!(event instanceof KeyboardEvent)) {
        return;
      }
      const lastIndex = tabs.length - 1;
      const nextIndex = new Map<string, number>([
        ["ArrowRight", index === lastIndex ? 0 : index + 1],
        ["ArrowLeft", index === 0 ? lastIndex : index - 1],
        ["Home", 0],
        ["End", lastIndex],
      ]).get(event.key);
      const next = nextIndex === undefined ? undefined : tabs[nextIndex];
      if (next !== undefined) {
        event.preventDefault();
        selectAgent(next, true);
      }
    });
  });
  copyButton.addEventListener("click", () => {
    void copyPrompt();
  });
  termCopyButton.addEventListener("click", () => {
    void copyPrompt();
  });
}

function bindPrompts(): void {
  for (const root of document.querySelectorAll("[data-cm-prompt-root]")) {
    if (root instanceof HTMLElement) {
      bindPrompt(root);
    }
  }
}

document.addEventListener("astro:page-load", bindPrompts);
bindPrompts();
