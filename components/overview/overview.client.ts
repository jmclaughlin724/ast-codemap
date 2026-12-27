import {
  fillText,
  markSelected,
  nextTabForKey,
  onComponentPage,
  requiredAttribute,
  requiredElement,
} from "../shared/tab-fields.ts";

const CELL = 32;
const BURST_MS = 680;

interface Burst {
  column: number;
  row: number;
  startedAt: number;
}

interface PixelField {
  trace: (clientX: number, clientY: number) => void;
  burst: (clientX: number, clientY: number) => void;
  clear: () => void;
  dispose: () => void;
}

function createPixelField(root: HTMLElement, canvas: HTMLCanvasElement): PixelField {
  const context = canvas.getContext("2d");
  if (context === null) {
    throw new Error("The pixel-field canvas has no 2d context");
  }
  const still = (): boolean => root.getAttribute("data-co-paused") === "true";

  let brandColor = getComputedStyle(root).getPropertyValue("--brand").trim();
  const refreshBrandColor = (): void => {
    brandColor = getComputedStyle(root).getPropertyValue("--brand").trim();
  };

  let columns = 0;
  let rows = 0;
  let pixelRatio = 1;
  let lit = new Float32Array(0);
  let bursts: Burst[] = [];
  let running = false;
  let frameId = 0;

  const resize = (): void => {
    pixelRatio = Math.min(window.devicePixelRatio, 2);
    canvas.width = Math.round(canvas.clientWidth * pixelRatio);
    canvas.height = Math.round(canvas.clientHeight * pixelRatio);
    columns = Math.ceil(canvas.clientWidth / CELL);
    rows = Math.ceil(canvas.clientHeight / CELL);
    lit = new Float32Array(columns * rows);
  };

  const clear = (): void => {
    if (frameId !== 0) {
      cancelAnimationFrame(frameId);
      frameId = 0;
    }
    running = false;
    lit.fill(0);
    bursts = [];
    context.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
    context.clearRect(0, 0, canvas.width, canvas.height);
  };

  const inField = (column: number, row: number): boolean =>
    column >= 0 && row >= 0 && column < columns && row < rows;

  const light = (column: number, row: number, level: number): void => {
    const index = row * columns + column;
    const current = lit[index];
    if (inField(column, row) && current !== undefined && current < level) {
      lit[index] = level;
    }
  };

  const fillCell = (column: number, row: number, alpha: number): void => {
    context.fillStyle = brandColor;
    context.globalAlpha = alpha;
    context.fillRect(column * CELL + 1, row * CELL + 1, CELL - 1, CELL - 1);
    context.globalAlpha = 1;
  };

  const draw = (): void => {
    frameId = 0;
    if (still()) {
      clear();
      return;
    }
    context.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
    context.clearRect(0, 0, canvas.width, canvas.height);
    let active = false;
    const now = performance.now();

    lit.forEach((level, index) => {
      if (level < 0.01) {
        lit[index] = 0;
        return;
      }
      active = true;
      const column = index % columns;
      fillCell(column, (index - column) / columns, level * 0.22);
      lit[index] = level * 0.92;
    });

    bursts = bursts.filter((burst) => now - burst.startedAt <= BURST_MS);
    for (const burst of bursts) {
      const age = (now - burst.startedAt) / BURST_MS;
      const radius = Math.round(age * 9);
      const level = 0.85 * (1 - age);
      for (let offset = -radius; offset <= radius; offset++) {
        const ring = [
          { column: burst.column + offset, row: burst.row - radius },
          { column: burst.column + offset, row: burst.row + radius },
          { column: burst.column - radius, row: burst.row + offset },
          { column: burst.column + radius, row: burst.row + offset },
        ];
        for (const cell of ring) {
          if (inField(cell.column, cell.row)) {
            fillCell(cell.column, cell.row, level * 0.28);
            light(cell.column, cell.row, level * 0.25);
          }
        }
      }
      active = true;
    }

    if (active) {
      frameId = requestAnimationFrame(draw);
    } else {
      running = false;
    }
  };

  const start = (): void => {
    if (!running && !still()) {
      running = true;
      frameId = requestAnimationFrame(draw);
    }
  };

  resize();
  const resizeObserver = new ResizeObserver(resize);
  resizeObserver.observe(canvas);
  const themeObserver = new MutationObserver(refreshBrandColor);
  themeObserver.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["class", "data-theme", "style"],
  });

  return {
    trace: (clientX, clientY) => {
      const box = canvas.getBoundingClientRect();
      const outside =
        clientX < box.left || clientX > box.right || clientY < box.top || clientY > box.bottom;
      if (still() || outside) {
        return;
      }
      light(Math.floor((clientX - box.left) / CELL), Math.floor((clientY - box.top) / CELL), 0.72);
      start();
    },
    burst: (clientX, clientY) => {
      if (still()) {
        return;
      }
      const box = canvas.getBoundingClientRect();
      bursts.push({
        column: Math.floor((clientX - box.left) / CELL),
        row: Math.floor((clientY - box.top) / CELL),
        startedAt: performance.now(),
      });
      start();
    },
    clear,
    dispose: () => {
      clear();
      resizeObserver.disconnect();
      themeObserver.disconnect();
    },
  };
}

function showQuery(root: HTMLElement, chip: Element, focusTab: boolean): void {
  const id = requiredAttribute(chip, "data-vo-query");
  markSelected(root, "[data-vo-query]", "data-vo-query", id);
  requiredElement(root, "#cm-vo-query-panel").setAttribute(
    "aria-labelledby",
    `cm-vo-query-tab-${id}`,
  );
  fillText(root, "data-vo-query-fill", chip);
  const lines = requiredElement(root, `template[data-vo-query-lines="${id}"]`);
  if (!(lines instanceof HTMLTemplateElement)) {
    throw new TypeError(`[data-vo-query-lines="${id}"] must be a <template>`);
  }
  requiredElement(root, "#cm-vo-out").replaceChildren(lines.content.cloneNode(true));
  if (focusTab && chip instanceof HTMLElement) {
    chip.focus();
  }
}

function showStage(root: HTMLElement, tab: Element, focusTab: boolean): void {
  const id = requiredAttribute(tab, "data-vo-stage");
  markSelected(root, "[data-vo-stage]", "data-vo-stage", id);
  requiredElement(root, "#cm-vo-stage-panel").setAttribute(
    "aria-labelledby",
    `cm-vo-stage-tab-${id}`,
  );
  fillText(root, "data-vo-stage-fill", tab);
  const defaultValue = tab.getAttribute("data-default-value");
  const defaultBarWidth = tab.getAttribute("data-default-bar-width");
  const measure = requiredElement(root, "#cm-vo-stage-def-measure");
  const bar = requiredElement(root, "#cm-vo-stage-def-bar");
  if (!(measure instanceof HTMLElement) || !(bar instanceof HTMLElement)) {
    throw new TypeError("#cm-vo-stage-def-measure and #cm-vo-stage-def-bar must be HTML elements");
  }
  measure.hidden = defaultValue === null || defaultBarWidth === null;
  if (defaultValue !== null && defaultBarWidth !== null) {
    requiredElement(root, "#cm-vo-stage-def-val").textContent = defaultValue;
    bar.style.width = defaultBarWidth;
  }
  const hotNode = requiredAttribute(tab, "data-hot-node");
  for (const node of root.querySelectorAll("[data-vo-node]")) {
    const hot = node.id === hotNode;
    node.setAttribute("stroke", hot ? "var(--brand)" : requiredAttribute(node, "data-idle-stroke"));
    node.setAttribute("stroke-width", hot ? "2" : "1");
  }
  if (focusTab && tab instanceof HTMLElement) {
    tab.focus();
  }
}

onComponentPage("#cm-vo-root", (root) => {
  const canvas = requiredElement(root, "#cm-vo-pixels");
  if (!(canvas instanceof HTMLCanvasElement)) {
    throw new TypeError("#cm-vo-pixels must be a <canvas>");
  }
  const pause = requiredElement(root, "#cm-vo-pause");
  const motionQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
  const field = createPixelField(root, canvas);

  const setPaused = (paused: boolean): void => {
    root.setAttribute("data-co-paused", paused ? "true" : "false");
    pause.textContent = paused ? "Play motion" : "Pause motion";
    pause.setAttribute("aria-pressed", paused ? "true" : "false");
    if (paused) {
      field.clear();
    }
  };
  setPaused(motionQuery.matches);

  const onMotionChange = (event: MediaQueryListEvent): void => {
    setPaused(event.matches);
  };
  motionQuery.addEventListener("change", onMotionChange);
  document.addEventListener(
    "astro:before-swap",
    () => {
      motionQuery.removeEventListener("change", onMotionChange);
      field.dispose();
    },
    { once: true },
  );

  root.addEventListener(
    "pointermove",
    (event) => {
      if (event.pointerType === "mouse") {
        field.trace(event.clientX, event.clientY);
      }
    },
    { passive: true },
  );

  const terminal = requiredElement(root, "#cm-vo-term");
  const queryTabs = [...root.querySelectorAll("[data-vo-query]")];
  const stageTabs = [...root.querySelectorAll("[data-vo-stage]")];

  root.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const chip = event.target.closest("[data-vo-query]");
    if (chip !== null) {
      showQuery(root, chip, false);
      const box = terminal.getBoundingClientRect();
      field.burst(box.left - 16, box.top + box.height * 0.45);
    }
    const stageTab = event.target.closest("[data-vo-stage]");
    if (stageTab !== null) {
      showStage(root, stageTab, false);
    }
  });

  root.addEventListener("keydown", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const chip = event.target.closest("[data-vo-query]");
    if (chip !== null) {
      const next = nextTabForKey(queryTabs, chip, event.key);
      if (next !== undefined) {
        event.preventDefault();
        showQuery(root, next, true);
      }
      return;
    }
    const stageTab = event.target.closest("[data-vo-stage]");
    if (stageTab !== null) {
      const next = nextTabForKey(stageTabs, stageTab, event.key);
      if (next !== undefined) {
        event.preventDefault();
        showStage(root, next, true);
      }
    }
  });

  pause.addEventListener("click", () => {
    setPaused(root.getAttribute("data-co-paused") !== "true");
  });
});
