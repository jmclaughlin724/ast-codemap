/**
 * Browser-side binding the visual components share. Each component renders its figures into
 * `data-*` attributes at build time; these functions copy the selected tab's attributes into the
 * panel. A missing element or attribute is a markup error and throws.
 */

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

/** Sets `aria-selected` on every element matching `selector`: true where `attribute` equals `value`. */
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

/**
 * For every element under `root` that carries `attribute`, reads the field name the attribute
 * holds and writes the `source` element's `data-<field>` value as the element's text.
 */
export function fillText(root: ParentNode, attribute: string, source: Element): void {
  for (const target of root.querySelectorAll(`[${attribute}]`)) {
    target.textContent = requiredAttribute(source, `data-${requiredAttribute(target, attribute)}`);
  }
}

/** As `fillText`, but writes the value as the element's CSS width. */
export function fillWidth(root: ParentNode, attribute: string, source: Element): void {
  for (const target of root.querySelectorAll(`[${attribute}]`)) {
    if (!(target instanceof HTMLElement)) {
      throw new TypeError(`[${attribute}] must be an HTML element to take a width`);
    }
    target.style.width = requiredAttribute(source, `data-${requiredAttribute(target, attribute)}`);
  }
}

/**
 * Runs `init` once for each component root matching `selector` on every page that holds one.
 * Astro's client router keeps this module loaded across navigations and fires `astro:page-load`
 * after each one, so a page without the component is a normal case and not an error.
 */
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
