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
    tab.setAttribute("aria-selected", String(tab.getAttribute(attribute) === value));
  }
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
