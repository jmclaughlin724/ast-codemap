export function requiredAttribute(element: Element, name: string): string {
  const value = element.getAttribute(name);
  if (value === null) {
    throw new Error(`<${element.tagName.toLowerCase()}> has no ${name} attribute`);
  }
  return value;
}

export function requiredElement(root: ParentNode, selector: string): Element {
  const element = root.querySelector(selector);
  if (element === null) {
    throw new Error(`No element matches ${selector}`);
  }
  return element;
}

export function markSelected(
  root: ParentNode,
  selector: string,
  attribute: string,
  value: string,
): void {
  for (const tab of root.querySelectorAll(selector)) {
    const selected = tab.getAttribute(attribute) === value;
    tab.setAttribute("aria-selected", String(selected));
    tab.setAttribute("tabindex", selected ? "0" : "-1");
  }
}

export function nextTabForKey(
  tabs: readonly Element[],
  current: Element,
  key: string,
): Element | undefined {
  const index = tabs.indexOf(current);
  if (index < 0 || tabs.length === 0) {
    return undefined;
  }
  const lastIndex = tabs.length - 1;
  if (key === "ArrowRight") {
    return tabs[index === lastIndex ? 0 : index + 1];
  }
  if (key === "ArrowLeft") {
    return tabs[index === 0 ? lastIndex : index - 1];
  }
  if (key === "Home") {
    return tabs[0];
  }
  if (key === "End") {
    return tabs[lastIndex];
  }
  return undefined;
}

export function fillText(root: ParentNode, attribute: string, source: Element): void {
  for (const target of root.querySelectorAll(`[${attribute}]`)) {
    target.textContent = requiredAttribute(source, `data-${requiredAttribute(target, attribute)}`);
  }
}

export function fillWidth(root: ParentNode, attribute: string, source: Element): void {
  for (const target of root.querySelectorAll(`[${attribute}]`)) {
    if (!(target instanceof HTMLElement)) {
      throw new TypeError(`[${attribute}] must be an HTML element to take a width`);
    }
    target.style.width = requiredAttribute(source, `data-${requiredAttribute(target, attribute)}`);
  }
}

export function onComponentPage(selector: string, init: (root: HTMLElement) => void): void {
  const run = (): void => {
    for (const root of document.querySelectorAll(selector)) {
      if (root instanceof HTMLElement && root.dataset["ready"] !== "1") {
        root.dataset["ready"] = "1";
        init(root);
      }
    }
  };
  document.addEventListener("astro:page-load", run);
  run();
}
