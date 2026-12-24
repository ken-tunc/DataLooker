import { execFileSync } from "node:child_process";
import { globSync, readFileSync } from "node:fs";

/** The lines above a file's in-source tests: breaking a test says nothing. */
function tested(file) {
  const lines = readFileSync(file, "utf8").split("\n");
  return lines.findIndex((line) => line.startsWith("if (import.meta.vitest)"));
}

/** `file`'s lines that are not as they were at `commit`, as `[first, last]`. */
function changed(file, commit) {
  const diff = execFileSync("git", ["diff", "-U0", commit, "--", file], { encoding: "utf8" });
  return [...diff.matchAll(/^@@ -\S+ \+(\d+)(?:,(\d+))? @@/gm)]
    .map(([, first, count = "1"]) => [Number(first), Number(first) + Number(count) - 1])
    .filter(([first, last]) => first <= last);
}

const since = process.env.MUTATE_SINCE;
const untested = [];
const mutate = globSync("src/**/*.{ts,tsx}").flatMap((file) => {
  const end = tested(file);
  if (end < 1) {
    const code = !/^src\/(bindings|test)\/|\.test\.tsx?$/.test(file);
    if (since && code && changed(file, since).length > 0) untested.push(file);
    return [];
  }
  return (since ? changed(file, since) : [[1, end]])
    .filter(([first]) => first <= end)
    .map(([first, last]) => `${file}:${first}-${Math.min(last, end)}`);
});

// Left out in silence, a file no test here runs would read as one whose tests
// noticed everything.
if (untested.length > 0) {
  console.log(`Changed but not looked at, with no tests in the file:\n${untested.join("\n")}\n`);
}

export default {
  testRunner: "vitest",
  plugins: ["@stryker-mutator/vitest-runner", "./scripts/stryker-survivors.js"],
  // Stryker copies the whole folder and does not read `.gitignore`: Rust's build
  // alone is gigabytes.
  ignorePatterns: [
    "/src-tauri",
    "/bigquery-analyzer",
    "/.claude",
    "/dist",
    "/coverage",
    "/reports",
  ],
  vitest: { configFile: "vitest.mutation.config.ts" },
  // With nothing to mutate Stryker would fall back to a pattern of its own.
  mutate: mutate.length > 0 ? mutate : ["!**/*"],
  allowEmpty: true,
  // A constant is read once, so breaking it takes a run of every test, and what
  // survives is mostly wording.
  ignoreStatic: true,
  reporters: ["survivors", "clear-text", "html", "json"],
  // `survivors` has named the mutants by then.
  clearTextReporter: { allowColor: false, logTests: false, reportMutants: false, skipFull: true },
};
