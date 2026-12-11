/**
 * Browser script of `VisualOverview.astro`: the pixel field behind the hero, the sample terminal
 * queries, the agent lifecycle stage tabs and the motion toggle.
 */

import {
  fillText,
  markSelected,
  onComponentPage,
  requiredAttribute,
  requiredElement,
} from "./tab-fields.ts";

/** Side of one pixel-field cell, in CSS pixels. */
const CELL = 32;
const BURST_MS = 680;

interface Burst {
  column: number;
  row: number;
  startedAt: number;
}

interface PixelField {
  /** Lights the cell under a pointer position. */
  trace: (clientX: number, clientY: number) => void;
  /** Starts an expanding ring from a viewport position. */
  burst: (clientX: number, clientY: number) => void;
}

function createPixelField(root: HTMLElement, canvas: HTMLCanvasElement): PixelField {
  const context = canvas.getContext("2d");
  if (context === null) {
    throw new Error("The pixel-field canvas has no 2d context");
  }
  const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const still = (): boolean => reducedMotion || root.getAttribute("data-co-paused") === "true";

  let columns = 0;
  let rows = 0;
  let pixelRatio = 1;
  let lit = new Float32Array(0);
  let bursts: Burst[] = [];
  let running = false;

  const resize = (): void => {
    pixelRatio = Math.min(window.devicePixelRatio, 2);
    canvas.width = Math.round(canvas.clientWidth * pixelRatio);
    canvas.height = Math.round(canvas.clientHeight * pixelRatio);
    columns = Math.ceil(canvas.clientWidth / CELL);
    rows = Math.ceil(canvas.clientHeight / CELL);
    lit = new Float32Array(columns * rows);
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
    // The theme owns the brand colour (`theme.css`, `--brand`), in light and dark mode alike.
    context.fillStyle = getComputedStyle(root).getPropertyValue("--brand");
    context.globalAlpha = alpha;
    context.fillRect(column * CELL + 1, row * CELL + 1, CELL - 1, CELL - 1);
    context.globalAlpha = 1;
  };

  const draw = (): void => {
    if (root.getAttribute("data-co-paused") === "true") {
      running = false;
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
      requestAnimationFrame(draw);
    } else {
      running = false;
    }
  };

  const start = (): void => {
    if (!running && !still()) {
      running = true;
      requestAnimationFrame(draw);
    }
  };

  resize();
  new ResizeObserver(resize).observe(canvas);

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
  };
}

function showQuery(root: HTMLElement, chip: Element): void {
  const id = requiredAttribute(chip, "data-vo-query");
  markSelected(root, "[data-vo-query]", "data-vo-query", id);
  fillText(root, "data-vo-query-fill", chip);
  const lines = requiredElement(root, `template[data-vo-query-lines="${id}"]`);
  if (!(lines instanceof HTMLTemplateElement)) {
    throw new TypeError(`[data-vo-query-lines="${id}"] must be a <template>`);
  }
  requiredElement(root, "#cm-vo-out").replaceChildren(lines.content.cloneNode(true));
}

function showStage(root: HTMLElement, tab: Element): void {
  markSelected(root, "[data-vo-stage]", "data-vo-stage", requiredAttribute(tab, "data-vo-stage"));
  fillText(root, "data-vo-stage-fill", tab);
  // Only stages with a measured default-search figure carry these two attributes.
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
}

onComponentPage("#cm-vo-root", (root) => {
  const canvas = requiredElement(root, "#cm-vo-pixels");
  if (!(canvas instanceof HTMLCanvasElement)) {
    throw new TypeError("#cm-vo-pixels must be a <canvas>");
  }
  const field = createPixelField(root, canvas);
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
  root.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const chip = event.target.closest("[data-vo-query]");
    if (chip !== null) {
      showQuery(root, chip);
      const box = terminal.getBoundingClientRect();
      field.burst(box.left - 16, box.top + box.height * 0.45);
    }
    const stageTab = event.target.closest("[data-vo-stage]");
    if (stageTab !== null) {
      showStage(root, stageTab);
    }
  });

  const pause = requiredElement(root, "#cm-vo-pause");
  pause.addEventListener("click", () => {
    const paused = root.getAttribute("data-co-paused") === "true";
    root.setAttribute("data-co-paused", paused ? "false" : "true");
    pause.textContent = paused ? "Pause motion" : "Play motion";
  });
});
