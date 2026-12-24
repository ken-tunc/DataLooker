import { defineConfig } from "vite-plus";

// Stryker runs no browser tests, so it gets the in-source ones alone.
export default defineConfig({
  test: { include: [], includeSource: ["src/**/*.{ts,tsx}"] },
});
