/**
 * Browser script of `BenchmarkDeck.astro`: the accuracy task tabs and bar chart, the headless
 * agent task and token-mode tabs, and the Criterion filter field.
 */

import {
  fillText,
  fillWidth,
  markSelected,
  onComponentPage,
  requiredAttribute,
  requiredElement,
} from "./tab-fields.ts";

function showTask(root: HTMLElement, id: string): void {
  markSelected(root, "button[data-bd-task]", "data-bd-task", id);
  for (const group of root.querySelectorAll(".bar-group[data-bd-task]")) {
    group.classList.toggle("is-sel", group.getAttribute("data-bd-task") === id);
  }
  const tab = requiredElement(root, `button[data-bd-task="${id}"]`);
  fillText(root, "data-bd-task-fill", tab);
  fillWidth(root, "data-bd-task-width", tab);
  for (const stats of root.querySelectorAll("[data-bd-task-stats]")) {
    stats.classList.toggle("hidden", stats.getAttribute("data-bd-task-stats") !== id);
  }
}

function selectedValue(root: HTMLElement, attribute: string): string {
  return requiredAttribute(
    requiredElement(root, `[${attribute}][aria-selected="true"]`),
    attribute,
  );
}

function showHeadlessPanel(root: HTMLElement, task: string, metric: string): void {
  markSelected(root, "[data-bd-htask]", "data-bd-htask", task);
  markSelected(root, "[data-bd-hmetric]", "data-bd-hmetric", metric);
  for (const panel of root.querySelectorAll("[data-bd-hpanel-task]")) {
    const shown =
      panel.getAttribute("data-bd-hpanel-task") === task &&
      panel.getAttribute("data-bd-hpanel-metric") === metric;
    panel.classList.toggle("hidden", !shown);
  }
}

function filterMicro(root: HTMLElement, query: string): void {
  const term = query.trim().toLowerCase();
  for (const row of root.querySelectorAll("[data-bd-micro]")) {
    row.classList.toggle("hidden", !requiredAttribute(row, "data-bd-micro").includes(term));
  }
}

onComponentPage("#cm-bd-root", (root) => {
  root.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const task = event.target.closest("[data-bd-task]");
    if (task !== null) {
      showTask(root, requiredAttribute(task, "data-bd-task"));
    }
    const headlessTask = event.target.closest("[data-bd-htask]");
    if (headlessTask !== null) {
      showHeadlessPanel(
        root,
        requiredAttribute(headlessTask, "data-bd-htask"),
        selectedValue(root, "data-bd-hmetric"),
      );
    }
    const headlessMetric = event.target.closest("[data-bd-hmetric]");
    if (headlessMetric !== null) {
      showHeadlessPanel(
        root,
        selectedValue(root, "data-bd-htask"),
        requiredAttribute(headlessMetric, "data-bd-hmetric"),
      );
    }
  });
  root.addEventListener("keydown", (event) => {
    if (!(event.target instanceof Element) || (event.key !== "Enter" && event.key !== " ")) {
      return;
    }
    const group = event.target.closest(".bar-group[data-bd-task]");
    if (group !== null) {
      event.preventDefault();
      showTask(root, requiredAttribute(group, "data-bd-task"));
    }
  });
  requiredElement(root, "#cm-bd-filter").addEventListener("input", (event) => {
    if (event.target instanceof HTMLInputElement) {
      filterMicro(root, event.target.value);
    }
  });
});
