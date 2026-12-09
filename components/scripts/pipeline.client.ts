/** Browser script of `VisualPipelineChart.astro`: the sync-mode tabs and the graph-walk tabs. */

import {
  fillText,
  fillWidth,
  markSelected,
  onComponentPage,
  requiredAttribute,
  requiredElement,
} from "./tab-fields.ts";

/** The tab attribute that lists the numbers of the running parts, and the parts' own attribute. */
const PART_LISTS = [
  { list: "data-stages", part: "data-vp-stage" },
  { list: "data-connectors", part: "data-vp-connector" },
];

function setSyncMode(root: HTMLElement, tab: Element): void {
  markSelected(root, "[data-vp-sync]", "data-vp-sync", requiredAttribute(tab, "data-vp-sync"));
  for (const { list, part } of PART_LISTS) {
    const running = requiredAttribute(tab, list).split(" ");
    for (const element of root.querySelectorAll(`[${part}]`)) {
      const on = running.includes(requiredAttribute(element, part));
      element.classList.toggle("is-on", on);
      element.classList.toggle("is-skip", !on);
    }
  }
  fillText(root, "data-vp-sync-fill", tab);
  fillWidth(root, "data-vp-sync-width", tab);
}

function setGraphMode(root: HTMLElement, tab: Element): void {
  markSelected(root, "[data-vp-graph]", "data-vp-graph", requiredAttribute(tab, "data-vp-graph"));
  const falsePositive = requiredAttribute(tab, "data-false-positives") === "true";
  for (const part of root.querySelectorAll("[data-vp-graph-part]")) {
    part.classList.toggle("is-fp", falsePositive);
    part.classList.toggle("is-pruned", !falsePositive);
  }
  for (const badge of root.querySelectorAll("[data-vp-graph-badge]")) {
    badge.classList.toggle("is-fp", falsePositive);
  }
  fillText(root, "data-vp-graph-fill", tab);
}

onComponentPage("#cm-vp-root", (root) => {
  root.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const syncTab = event.target.closest("[data-vp-sync]");
    if (syncTab !== null) {
      setSyncMode(root, syncTab);
    }
    const graphTab = event.target.closest("[data-vp-graph]");
    if (graphTab !== null) {
      setGraphMode(root, graphTab);
    }
  });
  setSyncMode(root, requiredElement(root, '[data-vp-sync][aria-selected="true"]'));
  setGraphMode(root, requiredElement(root, '[data-vp-graph][aria-selected="true"]'));
});
