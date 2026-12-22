import type { TableWrites } from "../../bindings/TableWrites";
import type { Trial } from "../../bindings/Trial";

type Counts = Pick<TableWrites, "inserted" | "updated" | "deleted">;

export function countedRows(count: number): string {
  return `${count.toLocaleString("en-US")} ${count === 1 ? "row" : "rows"}`;
}

function listed(parts: string[]): string {
  if (parts.length < 2) return parts.join("");
  return `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}`;
}

function verbs({ inserted, updated, deleted }: Counts): string[] {
  return (
    [
      ["insert", inserted],
      ["update", updated],
      ["delete", deleted],
    ] as const
  ).flatMap(([verb, count]) => (count > 0 ? [`${verb} ${countedRows(count)}`] : []));
}

const named = ({ schema, table }: { schema: string; table: string }) => `${schema}.${table}`;

export function wouldDo(trial: Trial): string {
  const done = verbs(trial);
  if (done.length === 0) return `It would change no row of ${named(trial)}.`;
  const same =
    trial.unchanged === 0
      ? ""
      : trial.unchanged === trial.updated
        ? " Every row it updates already has these values."
        : ` ${countedRows(trial.unchanged)} of those it updates already ${
            trial.unchanged === 1 ? "has" : "have"
          } these values.`;
  return `It would ${listed(done)} in ${named(trial)}.${same}`;
}

export function wouldAlso(also: TableWrites[]): string {
  return `It would also ${listed(also.map((table) => `${listed(verbs(table))} in ${named(table)}`))}.`;
}

/**
 * The key and what changed, which is what there is to judge in an update of a
 * wide table. A row added or deleted is judged whole, and so is one no key names.
 */
export function columnsShown(trial: Trial): number[] {
  const every = trial.columns.map((_, at) => at);
  const whole = trial.inserted + trial.deleted > 0 || trial.changed_columns.length === 0;
  if (whole || trial.primary_key.length === 0) return every;
  return every.filter(
    (at) =>
      trial.changed_columns.includes(at) ||
      trial.primary_key.includes(trial.columns[at]?.name ?? ""),
  );
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;

  const trial = (over: Partial<Trial>): Trial => ({
    schema: "public",
    table: "orders",
    columns: ["id", "status", "note"].map((name) => ({ name, type_name: "TEXT", instant: false })),
    primary_key: ["id"],
    changed_columns: [],
    rows: [],
    inserted: 0,
    updated: 0,
    unchanged: 0,
    deleted: 0,
    also: [],
    elapsed_ms: 1,
    ...over,
  });

  describe("wouldDo", () => {
    it("counts what the statement would do", () => {
      expect(wouldDo(trial({ deleted: 1 }))).toBe("It would delete 1 row in public.orders.");
      expect(wouldDo(trial({ inserted: 2, updated: 1200 }))).toBe(
        "It would insert 2 rows and update 1,200 rows in public.orders.",
      );
      expect(wouldDo(trial({}))).toBe("It would change no row of public.orders.");
    });

    it("says when an update would leave rows as they are", () => {
      expect(wouldDo(trial({ updated: 3, unchanged: 1 }))).toContain(
        "1 row of those it updates already has these values.",
      );
      expect(wouldDo(trial({ updated: 3, unchanged: 3 }))).toContain("Every row it updates");
    });
  });

  describe("wouldAlso", () => {
    it("names each table with what happens in it", () => {
      const none = { schema: "public", inserted: 0, updated: 0, deleted: 0 };
      expect(
        wouldAlso([
          { ...none, table: "items", deleted: 4 },
          { ...none, table: "log", inserted: 1 },
        ]),
      ).toBe("It would also delete 4 rows in public.items and insert 1 row in public.log.");
    });
  });

  describe("columnsShown", () => {
    it("narrows an update to the key and what changed", () => {
      expect(columnsShown(trial({ updated: 1, changed_columns: [1] }))).toEqual([0, 1]);
    });

    it("shows every column of a row added, deleted, unchanged or without a key", () => {
      expect(columnsShown(trial({ deleted: 1 }))).toEqual([0, 1, 2]);
      expect(columnsShown(trial({ updated: 1 }))).toEqual([0, 1, 2]);
      const keyless = trial({ updated: 1, changed_columns: [1], primary_key: [] });
      expect(columnsShown(keyless)).toEqual([0, 1, 2]);
    });
  });
}
