import { AxeBuilder } from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import type { Locator, Page } from "@playwright/test";

const reference = ["configuration", "mcp-tools", "hooks", "lsp", "cli", "upstream-compatibility"];
const routes = [
  "",
  "quickstart",
  "integrations",
  "usage-guide",
  ...reference,
  "how-it-works",
  "benchmarks",
  "changelog",
];
const clipboardFailure = "Simulated clipboard failure";
const pendingClipboardFailure = new WeakSet<Page>();

test.beforeEach(async ({ context, page, baseURL }) => {
  if (!baseURL) throw new Error("Use the docs Playwright configuration");
  const { origin } = new URL(baseURL);
  await context.route(
    (url) => url.origin !== origin,
    (route) => route.abort("blockedbyclient"),
  );
  await context.routeWebSocket("**/*", (ws) => ws.close());
  page.on("pageerror", (error) => expect.soft(error, error.message).toBeUndefined());
  page.on("console", (message) => {
    if (message.type() !== "error") return;
    if (message.text().includes(clipboardFailure) && pendingClipboardFailure.delete(page)) return;
    expect.soft(message.type(), message.text()).not.toBe("error");
  });
});

async function openRoute(page: Page, route: string) {
  const response = await page.goto(route ? `${route}/` : "./");
  expect(response?.status(), page.url()).toBe(200);
  await expect(page.getByRole("main")).toBeVisible();
}

for (const theme of ["dark", "light"]) {
  for (const route of routes) {
    test(`/${route} in ${theme}: axe and rendered content`, async ({ page }) => {
      await page.addInitScript((value) => localStorage.setItem("blume-theme", value), theme);
      await openRoute(page, route);
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
      await page.evaluate(async () => {
        await document.fonts.ready;
      });
      const { violations } = await new AxeBuilder({ page }).analyze();
      expect(
        violations.map((v) => ({
          rule: v.id,
          help: v.help,
          targets: v.nodes.map((n) => n.target),
        })),
      ).toEqual([]);
      const issues = await page.evaluate(() => {
        const failures: string[] = [];
        for (const figure of document.querySelectorAll("figure")) {
          const images = Array.from(figure.querySelectorAll("img"));
          if (
            images.length &&
            !images.some(
              (image) =>
                image.checkVisibility({ visibilityProperty: true }) &&
                image.alt.trim() &&
                image.getAttribute("aria-hidden") !== "true",
            )
          ) {
            failures.push(`Unnamed figure: ${figure.textContent.slice(0, 80)}`);
          }
        }
        for (const paragraph of document.querySelectorAll("main p")) {
          if (
            [" - **", " - `", "<Tab", "</Tab"].some((token) =>
              paragraph.textContent.includes(token),
            )
          )
            failures.push(paragraph.textContent.slice(0, 120));
        }
        for (const link of document.querySelectorAll("a[rel], a[target]")) {
          if (!link.getAttribute("href")?.trim()) failures.push(link.outerHTML.slice(0, 120));
        }
        return failures;
      });
      expect(issues).toEqual([]);
    });
  }
}

for (const version of ["v0-5-5", "v0-5-6", "v0-5-7"]) {
  test(`changelog/${version}: footer headings do not depend on article sections`, async ({
    page,
  }) => {
    await openRoute(page, `changelog/${version}`);
    const footer = page.locator("footer[data-blume-footer]");
    await expect(footer.locator("h2").first()).toHaveText("Install CLI");
    await expect(footer.locator("nav h2").first()).toBeVisible();
    await expect(footer.locator("h1, h3, h4, h5, h6")).toHaveCount(0);
    const levels = await page
      .locator("h1, h2, h3, h4, h5, h6")
      .evaluateAll((headings) => headings.map((heading) => Number(heading.tagName.slice(1))));
    let previous = 0;
    for (const level of levels) {
      expect(level).toBeLessThanOrEqual(previous + 1);
      previous = level;
    }
  });
}

async function checkTabs(list: Locator) {
  const tabs = list.getByRole("tab", { includeHidden: true });
  const count = await tabs.count();
  expect(count).toBeGreaterThanOrEqual(2);
  async function checkSelection() {
    const state = await tabs.evaluateAll((elements) =>
      elements.map((tab) => {
        const controls = tab.getAttribute("aria-controls");
        const panel = controls ? document.getElementById(controls) : null;
        return {
          id: tab.id,
          selected: tab.getAttribute("aria-selected") === "true",
          index: tab.getAttribute("tabindex"),
          panel: controls === null || panel?.getAttribute("role") === "tabpanel",
          labelledBy: panel?.getAttribute("aria-labelledby")?.split(" "),
        };
      }),
    );
    expect(state).toHaveLength(count);
    expect(state.filter((item) => item.selected)).toHaveLength(1);
    for (const item of state) {
      expect(item.id).not.toBe("");
      expect(item.index).toBe(item.selected ? "0" : "-1");
      expect(item.panel).toBe(true);
      if (item.selected && item.labelledBy) expect(item.labelledBy).toContain(item.id);
    }
    return state.findIndex((item) => item.selected);
  }
  const selected = await checkSelection();
  await tabs.nth(selected).focus();
  async function pressAndCheck(key: string, index: number) {
    await list.page().keyboard.press(key);
    await expect(tabs.nth(index)).toBeFocused();
    expect(await checkSelection()).toBe(index);
  }
  await pressAndCheck("ArrowRight", (selected + 1) % count);
  await pressAndCheck("End", count - 1);
  await pressAndCheck("Home", 0);
}

for (const [route, minimum] of new Map([
  ["", 2],
  ["quickstart", 3],
  ["integrations", 2],
  ["how-it-works", 2],
  ["benchmarks", 4],
])) {
  test(`/${route}: keyboard navigation and associated panels`, async ({ page }) => {
    await openRoute(page, route);
    const lists = await page.getByRole("tablist", { includeHidden: true }).all();
    expect(lists.length).toBeGreaterThanOrEqual(minimum);
    await lists.reduce(async (previous, list) => {
      await previous;
      await checkTabs(list);
    }, Promise.resolve());
  });
}

for (const route of ["", "quickstart"]) {
  test(`/${route}: copy label recovers after rapid clicks and clipboard refusal`, async ({
    page,
  }) => {
    await openRoute(page, route);
    const button = page.locator(route ? "[data-cm-prompt-copy]" : "[data-co-footer-copy]").first();
    const label = route ? button.locator("[data-cm-prompt-label]") : button;
    const initial = (await label.innerText()).trim();
    expect(initial).not.toBe("");
    await page.evaluate(() => {
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: { writeText: () => Promise.resolve() },
      });
    });
    await button.dblclick();
    await expect(label).toContainText("Copied");
    await expect(label).toHaveText(initial);
    await page.evaluate((message) => {
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: { writeText: () => Promise.reject(new Error(message)) },
      });
    }, clipboardFailure);
    pendingClipboardFailure.add(page);
    await button.click();
    await expect(label).toHaveText("Copy failed");
    await expect(label).toHaveText(initial);
    expect(pendingClipboardFailure.has(page)).toBe(false);
  });
}

test("benchmark charts expose toggle state without interactive image children", async ({
  page,
}) => {
  await openRoute(page, "benchmarks");
  await expect(
    page.locator('svg[role="img"] :is(button, [role="button"], a, input, [tabindex="0"])'),
  ).toHaveCount(0);
  const button = page.locator('.bar-group[role="button"]').first();
  await expect(button).toBeVisible();
  expect(["false", "true"]).toContain(await button.getAttribute("aria-pressed"));
});

test("reference links and animation frame cost on the overview", async ({ page, baseURL }) => {
  await openRoute(page, "");
  const paths = await page
    .locator("footer a[href]")
    .evaluateAll((links) => links.map((link) => link.getAttribute("href")));
  for (const name of reference) {
    const path = new URL(name, baseURL).pathname;
    expect(paths.includes(path) || paths.includes(`${path}/`), path).toBe(true);
  }
  const overview = page.locator("#cm-vo-root");
  await overview.scrollIntoViewIfNeeded();
  await expect(overview.locator("#cm-vo-pixels")).toBeVisible();
  const reads = await overview.evaluate(async (element) => {
    const original = window.getComputedStyle;
    let calls = 0;
    window.getComputedStyle = (target, pseudo) => {
      calls += 1;
      return original.call(window, target, pseudo);
    };
    try {
      const box = element.getBoundingClientRect();
      element.dispatchEvent(
        new PointerEvent("pointermove", {
          bubbles: true,
          pointerType: "mouse",
          clientX: box.left + box.width / 2,
          clientY: box.top + box.height / 2,
        }),
      );
      await new Promise<void>((finish) => {
        let frames = 0;
        function next() {
          if (++frames === 4) finish();
          else requestAnimationFrame(next);
        }
        requestAnimationFrame(next);
      });
      return calls;
    } finally {
      window.getComputedStyle = original;
    }
  });
  expect(reads).toBe(0);
});

test.describe("reduced motion", () => {
  test.use({ reducedMotion: "reduce" });
  test("animation requires opt-in and the demo stays paused", async ({ page }) => {
    await openRoute(page, "");
    const overview = page.locator("#cm-vo-root");
    const button = page.locator("#cm-vo-pause");
    await expect(overview).toHaveAttribute("data-co-paused", "true");
    await expect(button).toHaveText("Play motion");
    await button.click();
    await expect(overview).toHaveAttribute("data-co-paused", "false");
    await expect(button).toHaveText("Pause motion");
    await button.click();
    await expect(overview).toHaveAttribute("data-co-paused", "true");
    await expect(page.locator("video").first()).toHaveJSProperty("autoplay", false);
    await expect(page.locator("video").first()).toHaveJSProperty("paused", true);
  });
});

test.describe("without JavaScript", () => {
  test.use({ javaScriptEnabled: false });
  test("the server renders the warm execution path", async ({ page }) => {
    await openRoute(page, "how-it-works");
    const chart = page.locator("#cm-vp-root");
    await expect(chart.locator('[data-vp-sync="warm"]')).toHaveAttribute("aria-selected", "true");
    const stages = await chart
      .locator(".vp-stage")
      .evaluateAll((nodes) =>
        nodes.map((node) => [
          node.querySelector(".t")?.textContent.trim(),
          node.classList.contains("is-on"),
          node.classList.contains("is-skip"),
        ]),
      );
    expect(stages).toEqual([
      ["1. Walk Tree", true, false],
      ["2. Verify Inputs", true, false],
      ["3. blake3", true, false],
      ["4. Rayon AST", false, true],
      ["5. Resolve Edges", false, true],
      ["6. SQLite WAL Query", true, false],
    ]);
    await expect(chart.locator(".is-pruned").first()).toBeAttached();
  });
});
