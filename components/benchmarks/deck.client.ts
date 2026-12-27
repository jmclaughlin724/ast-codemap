import {
  fillText,
  fillWidth,
  markSelected,
  nextTabForKey,
  onComponentPage,
  requiredAttribute,
  requiredElement,
} from "../shared/tab-fields.ts";

function showTask(root: HTMLElement, id: string, focusTab: boolean): void {
  markSelected(root, "button[data-bd-task]", "data-bd-task", id);
  requiredElement(root, "#cm-bd-task-panel").setAttribute(
    "aria-labelledby",
    `cm-bd-task-tab-${id}`,
  );
  for (const group of root.querySelectorAll(".bar-group[data-bd-task]")) {
    const selected = group.getAttribute("data-bd-task") === id;
    group.classList.toggle("is-sel", selected);
    group.setAttribute("aria-pressed", String(selected));
  }
  const tab = requiredElement(root, `button[data-bd-task="${id}"]`);
  fillText(root, "data-bd-task-fill", tab);
  fillWidth(root, "data-bd-task-width", tab);
  for (const stats of root.querySelectorAll("[data-bd-task-stats]")) {
    stats.classList.toggle("hidden", stats.getAttribute("data-bd-task-stats") !== id);
  }
  if (focusTab && tab instanceof HTMLElement) {
    tab.focus();
  }
}

function selectedValue(root: HTMLElement, attribute: string): string {
  return requiredAttribute(
    requiredElement(root, `[${attribute}][aria-selected="true"]`),
    attribute,
  );
}

function showHeadlessPanel(
  root: HTMLElement,
  task: string,
  metric: string,
  focusElement?: Element,
): void {
  markSelected(root, "[data-bd-htask]", "data-bd-htask", task);
  markSelected(root, "[data-bd-hmetric]", "data-bd-hmetric", metric);
  requiredElement(root, "#cm-bd-headless-panel").setAttribute(
    "aria-labelledby",
    `cm-bd-htask-tab-${task} cm-bd-hmetric-tab-${metric}`,
  );
  for (const panel of root.querySelectorAll("[data-bd-hpanel-task]")) {
    const shown =
      panel.getAttribute("data-bd-hpanel-task") === task &&
      panel.getAttribute("data-bd-hpanel-metric") === metric;
    panel.classList.toggle("hidden", !shown);
  }
  if (focusElement instanceof HTMLElement) {
    focusElement.focus();
  }
}

function filterMicro(root: HTMLElement, query: string): void {
  const term = query.trim().toLowerCase();
  for (const row of root.querySelectorAll("[data-bd-micro]")) {
    row.classList.toggle("hidden", !requiredAttribute(row, "data-bd-micro").includes(term));
  }
}

onComponentPage("#cm-bd-root", (root) => {
  const taskTabs = [...root.querySelectorAll("button[data-bd-task]")];
  const htaskTabs = [...root.querySelectorAll("[data-bd-htask]")];
  const hmetricTabs = [...root.querySelectorAll("[data-bd-hmetric]")];

  root.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const task = event.target.closest("[data-bd-task]");
    if (task !== null) {
      showTask(root, requiredAttribute(task, "data-bd-task"), false);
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
    if (!(event.target instanceof Element)) {
      return;
    }
    const taskTab = event.target.closest("button[data-bd-task]");
    if (taskTab !== null) {
      const next = nextTabForKey(taskTabs, taskTab, event.key);
      if (next !== undefined) {
        event.preventDefault();
        showTask(root, requiredAttribute(next, "data-bd-task"), true);
      }
      return;
    }
    const htaskTab = event.target.closest("[data-bd-htask]");
    if (htaskTab !== null) {
      const next = nextTabForKey(htaskTabs, htaskTab, event.key);
      if (next !== undefined) {
        event.preventDefault();
        showHeadlessPanel(
          root,
          requiredAttribute(next, "data-bd-htask"),
          selectedValue(root, "data-bd-hmetric"),
          next,
        );
      }
      return;
    }
    const hmetricTab = event.target.closest("[data-bd-hmetric]");
    if (hmetricTab !== null) {
      const next = nextTabForKey(hmetricTabs, hmetricTab, event.key);
      if (next !== undefined) {
        event.preventDefault();
        showHeadlessPanel(
          root,
          selectedValue(root, "data-bd-htask"),
          requiredAttribute(next, "data-bd-hmetric"),
          next,
        );
      }
      return;
    }
    if (event.key !== "Enter" && event.key !== " ") {
      return;
    }
    const group = event.target.closest(".bar-group[data-bd-task]");
    if (group !== null) {
      event.preventDefault();
      showTask(root, requiredAttribute(group, "data-bd-task"), false);
    }
  });

  requiredElement(root, "#cm-bd-filter").addEventListener("input", (event) => {
    if (event.target instanceof HTMLInputElement) {
      filterMicro(root, event.target.value);
    }
  });
});
