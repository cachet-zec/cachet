import { defineConfig } from "@playwright/test";

/**
 * End-to-end tests of the full stack: console → cachet-server → OrchardZSA
 * regtest node. Prerequisites (documented in docs/SETUP.md):
 *   - the regtest node and Postgres are up:
 *     `docker compose -f infra/docker-compose.yml up -d`
 *   - Sapling params are installed.
 * Playwright starts (or reuses) the Cachet server and the console itself.
 *
 * Real Halo2 proving happens in these tests, so timeouts are generous.
 */
export default defineConfig({
  testDir: "./e2e",
  timeout: 600_000,
  expect: { timeout: 30_000 },
  // The chain is a shared mutable resource: one worker, no parallelism.
  workers: 1,
  fullyParallel: false,
  retries: 0,
  reporter: process.env.CI ? [["github"], ["list"]] : [["list"]],
  use: {
    baseURL: "http://localhost:3000",
    trace: "retain-on-failure",
  },
  webServer: [
    {
      command: "cargo run --manifest-path ../server/Cargo.toml --bin cachet-server",
      port: 8080,
      reuseExistingServer: !process.env.CI,
      timeout: 300_000,
      // Every browser in the suite is one address (127.0.0.1), so the
      // whole suite counts as one client relaying more in a few minutes
      // than any one visitor would: the relay breaker gets a threshold
      // the scripted visitors cannot reach. The breaker has its own tests
      // (server/crates/api/tests/http.rs).
      env: { CACHET_BACKEND: "zsa", CACHET_RELAY_BREAKER: "400" },
    },
    {
      command: "pnpm dev",
      port: 3000,
      reuseExistingServer: !process.env.CI,
      timeout: 120_000,
      env: { NEXT_TELEMETRY_DISABLED: "1" },
    },
  ],
});
