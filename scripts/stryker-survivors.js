import { readFileSync } from "node:fs";
import { relative } from "node:path";

/** What the mutant replaced. Its lines and columns count from one. */
function original({ fileName, location: { start, end } }) {
  const lines = readFileSync(fileName, "utf8")
    .split("\n")
    .slice(start.line - 1, end.line);
  lines[lines.length - 1] = lines.at(-1).slice(0, end.column - 1);
  lines[0] = lines[0].slice(start.column - 1);
  return lines.join("\n");
}

function marked(sign, text) {
  return text.replaceAll(/^/gm, `${sign} `);
}

/**
 * Names each survivor as it is found. Stryker's own reporters write only once
 * every mutant is tried, so a run CI cuts off would have named none.
 */
const survivors = {
  onMutantTested(mutant) {
    if (mutant.status !== "Survived" && mutant.status !== "NoCoverage") return;
    const { fileName, location, mutatorName, replacement, status } = mutant;
    const { line, column } = location.start;
    console.log(
      `[${status}] ${mutatorName}\n` +
        `${relative("", fileName)}:${line}:${column}\n` +
        `${marked("-", original(mutant))}\n${marked("+", replacement)}\n`,
    );
  },
};

export const strykerPlugins = [{ kind: "Reporter", name: "survivors", value: survivors }];
