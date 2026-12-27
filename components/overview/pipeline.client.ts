import {
  fillText,
  fillWidth,
  markSelected,
  nextTabForKey,
  onComponentPage,
  requiredAttribute,
  requiredElement,
} from "../shared/tab-fields.ts";

const PART_LISTS = [
  { list: "data-stages", part: "data-vp-stage" },
  { list: "data-connectors", part: "data-vp-connector" },
];

function setSyncMode(root: HTMLElement, tab: Element, focusTab: boolean): void {
  const id = requiredAttribute(tab, "data-vp-sync");
  markSelected(root, "[data-vp-sync]", "data-vp-sync", id);
  requiredElement(root, "#cm-vp-sync-panel").setAttribute(
    "aria-labelledby",
    `cm-vp-sync-tab-${id}`,
  );
  for (const { list, part } of PART_LISTS) {
    const running = new Set(
      requiredAttribute(tab, list)
        .split(" ")
        .filter((item) => item !== ""),
    );
    for (const element of root.querySelectorAll(`[${part}]`)) {
      const on = running.has(requiredAttribute(element, part));
      element.classList.toggle("is-on", on);
      element.classList.toggle("is-skip", !on);
    }
  }
  fillText(root, "data-vp-sync-fill", tab);
  fillWidth(root, "data-vp-sync-width", tab);
  if (focusTab && tab instanceof HTMLElement) {
    tab.focus();
  }
}

function setGraphMode(root: HTMLElement, tab: Element, focusTab: boolean): void {
  const id = requiredAttribute(tab, "data-vp-graph");
  markSelected(root, "[data-vp-graph]", "data-vp-graph", id);
  requiredElement(root, "#cm-vp-graph-panel").setAttribute(
    "aria-labelledby",
    `cm-vp-graph-tab-${id}`,
  );
  const falsePositive = requiredAttribute(tab, "data-false-positives") === "true";
  for (const part of root.querySelectorAll("[data-vp-graph-part]")) {
    part.classList.toggle("is-fp", falsePositive);
    part.classList.toggle("is-pruned", !falsePositive);
  }
  for (const badge of root.querySelectorAll("[data-vp-graph-badge]")) {
    badge.classList.toggle("is-fp", falsePositive);
  }
  fillText(root, "data-vp-graph-fill", tab);
  if (focusTab && tab instanceof HTMLElement) {
    tab.focus();
  }
}

onComponentPage("#cm-vp-root", (root) => {
  const syncTabs = [...root.querySelectorAll("[data-vp-sync]")];
  const graphTabs = [...root.querySelectorAll("[data-vp-graph]")];

  root.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const syncTab = event.target.closest("[data-vp-sync]");
    if (syncTab !== null) {
      setSyncMode(root, syncTab, false);
    }
    const graphTab = event.target.closest("[data-vp-graph]");
    if (graphTab !== null) {
      setGraphMode(root, graphTab, false);
    }
  });

  root.addEventListener("keydown", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const syncTab = event.target.closest("[data-vp-sync]");
    if (syncTab !== null) {
      const next = nextTabForKey(syncTabs, syncTab, event.key);
      if (next !== undefined) {
        event.preventDefault();
        setSyncMode(root, next, true);
      }
      return;
    }
    const graphTab = event.target.closest("[data-vp-graph]");
    if (graphTab !== null) {
      const next = nextTabForKey(graphTabs, graphTab, event.key);
      if (next !== undefined) {
        event.preventDefault();
        setGraphMode(root, next, true);
      }
    }
  });

  setSyncMode(root, requiredElement(root, '[data-vp-sync][aria-selected="true"]'), false);
  setGraphMode(root, requiredElement(root, '[data-vp-graph][aria-selected="true"]'), false);
});
