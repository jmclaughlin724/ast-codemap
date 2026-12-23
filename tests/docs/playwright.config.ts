import { randomUUID } from "node:crypto";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { defineConfig } from "@playwright/test";

const port = 43179;

export default defineConfig({
  forbidOnly: true,
  fullyParallel: true,
  workers: 2,
  reporter: "dot",
  outputDir: join(tmpdir(), `codemap-a11y-${randomUUID()}`),
  use: {
    baseURL: `http://127.0.0.1:${port}/ast-codemap/`,
    viewport: { width: 1280, height: 900 },
    serviceWorkers: "block",
  },
  webServer: {
    command: `npm run preview -- --host=127.0.0.1 --port=${port}`,
    cwd: resolve(import.meta.dirname, "../.."),
    env: { ASTRO_TELEMETRY_DISABLED: "1", DOCS_SERVER: "0", npm_config_offline: "true" },
    port,
    reuseExistingServer: false,
  },
});
