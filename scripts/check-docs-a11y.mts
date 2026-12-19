import assert from "node:assert/strict";
import { createServer } from "node:http";
import type { ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { readFile, stat } from "node:fs/promises";
import { extname, isAbsolute, join, relative, resolve } from "node:path";
import { AxeBuilder } from "@axe-core/playwright";
import { chromium, expect } from "@playwright/test";
import type { Browser, Page } from "@playwright/test";

const ROOT = resolve(import.meta.dirname, "..");
const DIST = join(ROOT, "dist");
const BASE_PATH = "/ast-codemap";

const ROUTES = [
  "/",
  "/quickstart/",
  "/integrations/",
  "/usage-guide/",
  "/configuration/",
  "/mcp-tools/",
  "/hooks/",
  "/lsp/",
  "/cli/",
  "/upstream-compatibility/",
  "/how-it-works/",
  "/benchmarks/",
  "/changelog/",
];

const TABLIST_ROUTES = ["/", "/quickstart/", "/integrations/", "/how-it-works/", "/benchmarks/"];

const REFERENCE_ROUTES = [
  `${BASE_PATH}/configuration`,
  `${BASE_PATH}/mcp-tools`,
  `${BASE_PATH}/hooks`,
  `${BASE_PATH}/lsp`,
  `${BASE_PATH}/cli`,
  `${BASE_PATH}/upstream-compatibility`,
];

const MIME_BY_EXT = new Map<string, string>([
  [".html", "text/html; charset=utf-8"],
  [".css", "text/css; charset=utf-8"],
  [".js", "application/javascript; charset=utf-8"],
  [".mjs", "application/javascript; charset=utf-8"],
  [".json", "application/json; charset=utf-8"],
  [".svg", "image/svg+xml"],
  [".png", "image/png"],
  [".webp", "image/webp"],
  [".mp4", "video/mp4"],
  [".woff2", "font/woff2"],
  [".xml", "application/xml; charset=utf-8"],
  [".txt", "text/plain; charset=utf-8"],
  [".md", "text/markdown; charset=utf-8"],
  [".mdx", "text/markdown; charset=utf-8"],
  [".ico", "image/x-icon"],
]);

async function resolveDistFile(pathname: string): Promise<string | null> {
  const stripped = pathname.startsWith(BASE_PATH) ? pathname.slice(BASE_PATH.length) : pathname;
  let trimmed = stripped.replaceAll("\\", "/");
  while (trimmed.startsWith("/")) {
    trimmed = trimmed.slice(1);
  }
  const candidates =
    trimmed.length === 0
      ? [join(DIST, "index.html")]
      : [join(DIST, trimmed), join(DIST, trimmed, "index.html"), join(DIST, `${trimmed}.html`)];
  const checks = await Promise.all(
    candidates.map(async (candidate) => {
      const resolved = resolve(candidate);
      const rel = relative(DIST, resolved);
      if (rel.startsWith("..") || isAbsolute(rel)) {
        return null;
      }
      try {
        const info = await stat(resolved);
        return info.isFile() ? resolved : null;
      } catch {
        return null;
      }
    }),
  );
  return checks.find((found) => found !== null) ?? null;
}

async function serveRequest(pathname: string, res: ServerResponse): Promise<void> {
  const file = await resolveDistFile(pathname);
  if (file === null) {
    res.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
    res.end("Not found");
    return;
  }
  const body = await readFile(file);
  const mime = MIME_BY_EXT.get(extname(file)) ?? "application/octet-stream";
  res.writeHead(200, { "content-type": mime });
  res.end(body);
}

async function startServer(): Promise<{ origin: string; close: () => Promise<void> }> {
  const server = createServer((req, res) => {
    const rawUrl = req.url ?? "/";
    const pathname = new URL(rawUrl, "http://127.0.0.1").pathname;
    void serveRequest(pathname, res).catch((err: unknown) => {
      process.stderr.write(`Local docs HTTP server error for ${pathname}: ${String(err)}\n`);
      if (!res.headersSent) {
        res.writeHead(500, { "content-type": "text/plain; charset=utf-8" });
      }
      if (!res.writableEnded) {
        res.end("Internal Server Error");
      }
    });
  });

  await new Promise<void>((resolveReady, rejectReady) => {
    server.once("error", rejectReady);
    server.listen(0, "127.0.0.1", () => {
      resolveReady();
    });
  });

  const address: string | AddressInfo | null = server.address();
  if (address === null || typeof address === "string") {
    throw new Error("Expected TCP AddressInfo from local docs HTTP server");
  }
  return {
    origin: `http://127.0.0.1:${String(address.port)}`,
    close: () =>
      new Promise<void>((resolveClosed, rejectClosed) => {
        server.close((error) => {
          if (error) {
            rejectClosed(error);
            return;
          }
          resolveClosed();
        });
      }),
  };
}

function pageUrl(origin: string, route: string): string {
  return `${origin}${BASE_PATH}${route}`;
}

interface AuditSnapshot {
  missingFigureAlts: string[];
  brokenParagraphs: string[];
  linksWithoutHref: string[];
}

async function auditPageMarkup(page: Page): Promise<AuditSnapshot> {
  return page.evaluate(() => {
    const missingFigureAlts: string[] = [];
    for (const figure of document.querySelectorAll("figure")) {
      const imgs = [...figure.querySelectorAll("img")];
      if (imgs.length === 0) {
        continue;
      }
      const visibleNamed = imgs.some((img) => {
        const style = window.getComputedStyle(img);
        const visible = style.display !== "none" && style.visibility !== "hidden";
        const alt = (img.getAttribute("alt") ?? "").trim();
        return visible && alt.length > 0 && img.getAttribute("aria-hidden") !== "true";
      });
      if (!visibleNamed) {
        missingFigureAlts.push(figure.textContent.trim().slice(0, 80) || "figure");
      }
    }

    const brokenParagraphs: string[] = [];
    for (const paragraph of document.querySelectorAll("main p")) {
      const text = paragraph.textContent;
      if (
        text.includes(" - **") ||
        text.includes(" - `") ||
        text.includes("<Tab") ||
        text.includes("</Tab")
      ) {
        brokenParagraphs.push(text.slice(0, 120));
      }
    }

    const linksWithoutHref: string[] = [];
    for (const anchor of document.querySelectorAll("a[rel], a[target]")) {
      const href = (anchor.getAttribute("href") ?? "").trim();
      if (href.length === 0) {
        linksWithoutHref.push(anchor.outerHTML.slice(0, 120));
      }
    }

    return { missingFigureAlts, brokenParagraphs, linksWithoutHref };
  });
}

async function verifySingleTablist(page: Page, route: string, index: number): Promise<void> {
  const tablist = page.locator('[role="tablist"]').nth(index);
  const tabs = tablist.locator('[role="tab"]');
  const count = await tabs.count();
  assert.ok(count >= 2, `${route} tablist #${String(index)} must have at least 2 tabs`);

  const initialState = await tablist.evaluate((list) => {
    const buttons = [...list.querySelectorAll('[role="tab"]')];
    return buttons.map((button) => ({
      id: button.id,
      selected: button.getAttribute("aria-selected"),
      tabindex: button.getAttribute("tabindex"),
      controls: button.getAttribute("aria-controls"),
    }));
  });

  const selectedEntries = initialState.filter((item) => item.selected === "true");
  assert.equal(
    selectedEntries.length,
    1,
    `${route} tablist #${String(index)} must have exactly 1 aria-selected="true" tab`,
  );
  await Promise.all(
    initialState.map(async (entry) => {
      assert.ok(entry.id.length > 0, `${route} tablist #${String(index)} tab missing id`);
      assert.equal(
        entry.tabindex,
        entry.selected === "true" ? "0" : "-1",
        `${route} tablist #${String(index)} tab ${entry.id} must use roving tabindex`,
      );
      if (entry.controls !== null) {
        const panelRole = await page.locator(`#${entry.controls}`).getAttribute("role");
        assert.equal(
          panelRole,
          "tabpanel",
          `${route} tab ${entry.id} aria-controls=${entry.controls} must reference role="tabpanel"`,
        );
      }
    }),
  );

  const firstSelectedIndex = initialState.findIndex((item) => item.selected === "true");
  const firstSelected = tabs.nth(firstSelectedIndex);
  await firstSelected.focus();
  await page.keyboard.press("ArrowRight");
  const expectedNext = (firstSelectedIndex + 1) % count;
  const nextTab = tabs.nth(expectedNext);
  assert.equal(
    await nextTab.getAttribute("aria-selected"),
    "true",
    `${route} tablist #${String(index)} ArrowRight must select tab ${String(expectedNext)}`,
  );
  assert.equal(
    await nextTab.getAttribute("tabindex"),
    "0",
    `${route} tablist #${String(index)} ArrowRight must move roving tabindex to 0`,
  );
  const activeIdAfterRight = await page.evaluate(() => document.activeElement?.id ?? "");
  const nextId = await nextTab.getAttribute("id");
  assert.equal(
    activeIdAfterRight,
    nextId,
    `${route} tablist #${String(index)} ArrowRight must move focus to ${String(nextId)}`,
  );

  const nextControls = await nextTab.getAttribute("aria-controls");
  if (nextControls !== null && nextId !== null) {
    const labelledBy = await page.locator(`#${nextControls}`).getAttribute("aria-labelledby");
    if (labelledBy !== null) {
      assert.ok(
        labelledBy.split(" ").includes(nextId),
        `${route} tabpanel #${nextControls} aria-labelledby (${labelledBy}) must include active tab ${nextId}`,
      );
    }
  }

  await page.keyboard.press("End");
  assert.equal(
    await tabs.nth(count - 1).getAttribute("aria-selected"),
    "true",
    `${route} tablist #${String(index)} End must select last tab`,
  );
  await page.keyboard.press("Home");
  assert.equal(
    await tabs.nth(0).getAttribute("aria-selected"),
    "true",
    `${route} tablist #${String(index)} Home must select first tab`,
  );
}

async function verifyTablistsOnPage(page: Page, route: string): Promise<number> {
  const tablistCount = await page.locator('[role="tablist"]').count();
  const checkNext = async (index: number): Promise<void> => {
    if (index >= tablistCount) {
      return;
    }
    await verifySingleTablist(page, route, index);
    await checkNext(index + 1);
  };
  await checkNext(0);
  return tablistCount;
}

function attachErrorListeners(
  target: Page,
  consoleErrors: string[],
  pageErrors: string[],
  ignoreSimulatedClipboard: boolean,
): void {
  target.on("console", (message) => {
    if (
      message.type() === "error" &&
      (!ignoreSimulatedClipboard || !message.text().includes("Simulated clipboard failure"))
    ) {
      consoleErrors.push(`${target.url()}: ${message.text()}`);
    }
  });
  target.on("pageerror", (error) => {
    pageErrors.push(`${target.url()}: ${error.message}`);
  });
}

async function auditSingleThemeRoute(
  page: Page,
  origin: string,
  route: string,
  theme: "dark" | "light",
): Promise<void> {
  await page.goto(pageUrl(origin, route), { waitUntil: "load" });
  await page.evaluate(async () => {
    await document.fonts.ready;
  });

  const axe = await new AxeBuilder({ page }).analyze();
  if (axe.violations.length > 0) {
    const summary = axe.violations
      .map((v) => `${v.id} (${String(v.nodes.length)}): ${v.help}`)
      .join("\n");
    throw new Error(`Axe violations on ${route} [${theme}]:\n${summary}`);
  }

  const snapshot = await auditPageMarkup(page);
  assert.deepEqual(
    snapshot.missingFigureAlts,
    [],
    `Visible figure image missing alt on ${route} [${theme}]`,
  );
  assert.deepEqual(
    snapshot.brokenParagraphs,
    [],
    `Collapsed markdown or raw MDX tag on ${route} [${theme}]`,
  );
  assert.deepEqual(
    snapshot.linksWithoutHref,
    [],
    `Anchor with rel/target missing href after hydration on ${route} [${theme}]`,
  );
}

async function auditThemeRoutes(
  browser: Browser,
  origin: string,
  theme: "dark" | "light",
  consoleErrors: string[],
  pageErrors: string[],
): Promise<void> {
  const themeContext = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  await themeContext.addInitScript((nextTheme: "dark" | "light") => {
    window.localStorage.setItem("blume-theme", nextTheme);
  }, theme);
  const queue = [...ROUTES];
  const workerCount = Math.min(4, queue.length);

  const runWorker = async (): Promise<void> => {
    const themePage = await themeContext.newPage();
    attachErrorListeners(themePage, consoleErrors, pageErrors, false);
    const next = async (): Promise<void> => {
      const route = queue.shift();
      if (route === undefined) {
        return;
      }
      await auditSingleThemeRoute(themePage, origin, route, theme);
      await next();
    };
    try {
      await next();
    } finally {
      await themePage.close();
    }
  };

  try {
    await Promise.all(Array.from({ length: workerCount }, () => runWorker()));
  } finally {
    await themeContext.close();
  }
}

async function verifyTablistRoutes(
  browser: Browser,
  origin: string,
  consoleErrors: string[],
  pageErrors: string[],
): Promise<number> {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  try {
    const counts = await Promise.all(
      TABLIST_ROUTES.map(async (route) => {
        const page = await context.newPage();
        attachErrorListeners(page, consoleErrors, pageErrors, false);
        try {
          await page.goto(pageUrl(origin, route), { waitUntil: "load" });
          return await verifyTablistsOnPage(page, route);
        } finally {
          await page.close();
        }
      }),
    );
    return counts.reduce((sum, count) => sum + count, 0);
  } finally {
    await context.close();
  }
}

async function verifyCopyButtonRecovery(
  page: Page,
  buttonSelector: string,
  labelSelector: string | null,
): Promise<void> {
  const button = page.locator(buttonSelector).first();
  const labelTarget = labelSelector === null ? button : button.locator(labelSelector).first();
  const originalLabel = (await labelTarget.textContent())?.trim() ?? "";
  assert.ok(originalLabel.length > 0, `Copy button ${buttonSelector} must have non-empty label`);

  await page.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: () => Promise.resolve(),
      },
    });
  });

  await button.click();
  await page.waitForTimeout(150);
  await button.click();
  await expect(labelTarget).not.toHaveText(originalLabel);
  await expect(
    labelTarget,
    `${buttonSelector} label must restore after rapid double-click`,
  ).toHaveText(originalLabel);

  await page.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: () => Promise.reject(new Error("Simulated clipboard failure")),
      },
    });
  });

  await button.click();
  await expect(labelTarget).not.toHaveText(originalLabel);
  await expect(
    labelTarget,
    `${buttonSelector} label must restore after clipboard write failure`,
  ).toHaveText(originalLabel);
}

async function runInteractiveSuite(
  browser: Browser,
  origin: string,
  consoleErrors: string[],
  pageErrors: string[],
): Promise<void> {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  try {
    const [benchmarksPage, homePage, quickstartPage] = await Promise.all([
      context.newPage(),
      context.newPage(),
      context.newPage(),
    ]);
    attachErrorListeners(benchmarksPage, consoleErrors, pageErrors, true);
    attachErrorListeners(homePage, consoleErrors, pageErrors, true);
    attachErrorListeners(quickstartPage, consoleErrors, pageErrors, true);

    await Promise.all([
      (async (): Promise<void> => {
        await benchmarksPage.goto(pageUrl(origin, "/benchmarks/"), { waitUntil: "load" });
        const nestedInteractiveInSvgImg = await benchmarksPage.evaluate(() => {
          let bad = 0;
          for (const svg of document.querySelectorAll('svg[role="img"]')) {
            if (svg.querySelector('button, [role="button"], a, input, [tabindex="0"]') !== null) {
              bad += 1;
            }
          }
          return bad;
        });
        assert.equal(
          nestedInteractiveInSvgImg,
          0,
          'svg[role="img"] must not contain interactive children',
        );
        const barButtons = benchmarksPage.locator('.bar-group[role="button"]');
        assert.ok(
          (await barButtons.count()) >= 1,
          "BenchmarkDeck must render interactive .bar-group buttons",
        );
        const firstPressed = await barButtons.first().getAttribute("aria-pressed");
        assert.ok(
          firstPressed === "true" || firstPressed === "false",
          ".bar-group button must expose aria-pressed",
        );
      })(),
      (async (): Promise<void> => {
        await homePage.goto(pageUrl(origin, "/"), { waitUntil: "load" });
        const footerHrefs = await homePage.evaluate(() =>
          [...document.querySelectorAll("footer a[href]")].map(
            (el) => el.getAttribute("href") ?? "",
          ),
        );
        for (const expectedRef of REFERENCE_ROUTES) {
          assert.ok(
            footerHrefs.some((href) => href === expectedRef || href === `${expectedRef}/`),
            `Footer missing Reference route ${expectedRef}`,
          );
        }
        const getComputedStyleCallsDuringRaf = await homePage.evaluate(
          () =>
            new Promise<number>((resolveCount) => {
              let calls = 0;
              const original = window.getComputedStyle;
              window.getComputedStyle = (...args: Parameters<typeof window.getComputedStyle>) => {
                calls += 1;
                return original.apply(window, args);
              };
              const root = document.querySelector("#cm-vo-root");
              const canvas = document.querySelector("#cm-vo-pixels");
              if (root !== null && canvas !== null) {
                const box = canvas.getBoundingClientRect();
                root.dispatchEvent(
                  new PointerEvent("pointermove", {
                    pointerType: "mouse",
                    clientX: box.left + 40,
                    clientY: box.top + 40,
                    bubbles: true,
                  }),
                );
              }
              let frames = 0;
              const step = (): void => {
                frames += 1;
                if (frames >= 4) {
                  window.getComputedStyle = original;
                  resolveCount(calls);
                  return;
                }
                window.requestAnimationFrame(step);
              };
              window.requestAnimationFrame(step);
            }),
        );
        assert.equal(
          getComputedStyleCallsDuringRaf,
          0,
          "overview.client.ts must not call getComputedStyle inside requestAnimationFrame",
        );
        await verifyCopyButtonRecovery(homePage, "[data-co-footer-copy]", null);
      })(),
      (async (): Promise<void> => {
        await quickstartPage.goto(pageUrl(origin, "/quickstart/"), { waitUntil: "load" });
        await verifyCopyButtonRecovery(
          quickstartPage,
          "[data-cm-prompt-copy]",
          "[data-cm-prompt-label]",
        );
      })(),
    ]);
  } finally {
    await context.close();
  }
}

async function runReducedMotionSuite(browser: Browser, origin: string): Promise<void> {
  const reducedContext = await browser.newContext({
    viewport: { width: 1280, height: 900 },
    reducedMotion: "reduce",
  });
  try {
    const reducedPage = await reducedContext.newPage();
    await reducedPage.goto(pageUrl(origin, "/"), { waitUntil: "load" });

    assert.equal(
      await reducedPage.locator("#cm-vo-root").getAttribute("data-co-paused"),
      "true",
      "VisualOverview must start paused under prefers-reduced-motion: reduce",
    );
    assert.equal((await reducedPage.locator("#cm-vo-pause").textContent())?.trim(), "Play motion");
    await reducedPage.locator("#cm-vo-pause").click();
    assert.equal(
      await reducedPage.locator("#cm-vo-root").getAttribute("data-co-paused"),
      "false",
      "Clicking Play motion must unpause VisualOverview even under prefers-reduced-motion",
    );
    assert.equal((await reducedPage.locator("#cm-vo-pause").textContent())?.trim(), "Pause motion");
    await reducedPage.locator("#cm-vo-pause").click();
    assert.equal(await reducedPage.locator("#cm-vo-root").getAttribute("data-co-paused"), "true");

    const videoState = await reducedPage.evaluate(() => {
      const video = document.querySelector("video");
      if (video === null) {
        return null;
      }
      return { autoplay: video.autoplay, paused: video.paused };
    });
    assert.ok(videoState !== null, "Expected DemoVideo <video> on /");
    assert.equal(videoState.autoplay, false, "DemoVideo must not set autoplay attribute");
    assert.equal(
      videoState.paused,
      true,
      "DemoVideo must remain paused under prefers-reduced-motion",
    );
  } finally {
    await reducedContext.close();
  }
}

async function runNoJsSuite(browser: Browser, origin: string): Promise<void> {
  const noJsContext = await browser.newContext({
    viewport: { width: 1280, height: 900 },
    javaScriptEnabled: false,
  });
  try {
    const noJsPage = await noJsContext.newPage();
    await noJsPage.goto(pageUrl(origin, "/how-it-works/"), {
      waitUntil: "domcontentloaded",
    });
    const ssrState = await noJsPage.evaluate(() => ({
      activeStages: document.querySelectorAll("#cm-vp-root .vp-stage.is-on").length,
      skippedStages: document.querySelectorAll("#cm-vp-root .vp-stage.is-skip").length,
      prunedParts: document.querySelectorAll("#cm-vp-root .is-pruned").length,
    }));
    assert.equal(
      ssrState.activeStages,
      3,
      "VisualPipelineChart warm SSR mode must mark stages 1, 2, 6 .is-on without JS",
    );
    assert.equal(
      ssrState.skippedStages,
      3,
      "VisualPipelineChart warm SSR mode must mark stages 3, 4, 5 .is-skip without JS",
    );
    assert.ok(
      ssrState.prunedParts >= 1,
      "VisualPipelineChart must render SSR .is-pruned graph parts without JS",
    );
  } finally {
    await noJsContext.close();
  }
}

async function main(): Promise<void> {
  const server = await startServer();
  let browser: Browser | undefined;

  try {
    browser = await chromium.launch({ headless: true });
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];

    const [, , totalTablists] = await Promise.all([
      auditThemeRoutes(browser, server.origin, "dark", consoleErrors, pageErrors),
      auditThemeRoutes(browser, server.origin, "light", consoleErrors, pageErrors),
      verifyTablistRoutes(browser, server.origin, consoleErrors, pageErrors),
      runInteractiveSuite(browser, server.origin, consoleErrors, pageErrors),
      runReducedMotionSuite(browser, server.origin),
      runNoJsSuite(browser, server.origin),
    ]);

    assert.ok(
      totalTablists >= 8,
      `Expected at least 8 WAI-ARIA tablists, found ${String(totalTablists)}`,
    );
    assert.deepEqual(pageErrors, [], `Unhandled page errors:\n${pageErrors.join("\n")}`);
    assert.deepEqual(consoleErrors, [], `Console errors:\n${consoleErrors.join("\n")}`);

    process.stdout.write(
      `✓ Docs a11y & interaction suite passed (${String(ROUTES.length)} routes × 2 themes, ${String(totalTablists)} tablists, reduced-motion, no-JS SSR)\n`,
    );
  } finally {
    await browser?.close();
    await server.close();
  }
}

await main();
