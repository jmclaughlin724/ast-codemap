/** Browser script of `VisualPipelineChart.astro`: the sync-mode tabs and the graph-walk tabs. */

import {
  fillText,
  fillWidth,
  markSelected,
  onComponentPage,
  requiredAttribute,
} from "./tab-fields.ts";

function setSyncMode(root: HTMLElement, tab: Element): void {
  markSelected(root, "[data-vp-sync]", "data-vp-sync", requiredAttribute(tab, "data-vp-sync"));
  const stages = requiredAttribute(tab, "data-stages").split(" ");
  for (const stage of root.querySelectorAll("[data-vp-stage]")) {
    const on = stages.includes(requiredAttribute(stage, "data-vp-stage"));
    stage.classList.toggle("is-on", on);
    stage.classList.toggle("is-skip", !on);
  }
  const connectors = requiredAttribute(tab, "data-connectors").split(" ");
  for (const connector of root.querySelectorAll("[data-vp-connector]")) {
    const on = connectors.includes(requiredAttribute(connector, "data-vp-connector"));
    connector.classList.toggle("is-on", on);
    connector.classList.toggle("is-skip", !on);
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

function selectedTab(root: HTMLElement, attribute: string): Element {
  const tab = root.querySelector(`[${attribute}][aria-selected="true"]`);
  if (tab === null) {
    throw new Error(`No [${attribute}] tab is selected`);
  }
  return tab;
}

onComponentPage("cm-vp-root", (root) => {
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
  setSyncMode(root, selectedTab(root, "data-vp-sync"));
  setGraphMode(root, selectedTab(root, "data-vp-graph"));
});
