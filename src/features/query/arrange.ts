import type { QueryResult } from "../../bindings/QueryResult";
import { formatCell } from "./cell";

/** A column by its place, because a statement may return two of one name. */
export type ColumnSort = { column: number; descending: boolean };

/**
 * What a click on a column's header sorts by next. The third click undoes the
 * sort, since the order a statement gave its rows may be one it asked for.
 */
export function nextSort(sort: ColumnSort | null, column: number): ColumnSort | null {
  if (sort?.column !== column) return { column, descending: false };
  return sort.descending ? null : { column, descending: true };
}

/**
 * The places of `result`'s rows, sorted by the values as the driver sent them
 * rather than as the grid shows them: a zone that sets its clocks back shows
 * one hour twice. NULL comes last either way, since it is not what a sort is
 * looking for.
 */
export function sortedOrder({ columns, rows }: QueryResult, sort: ColumnSort): number[] {
  const compare = comparing(columns[sort.column]?.type_name ?? "");
  const direction = sort.descending ? -1 : 1;
  const [nulls, values]: [number[], number[]] = [[], []];
  rows.forEach((row, at) => ((row[sort.column] ?? null) === null ? nulls : values).push(at));
  const order = compare(values.map((at) => rows[at]?.[sort.column]));
  // Places compared last keep equal rows as they came, in either direction.
  const places = values.map((_, at) => at).sort((a, b) => direction * order(a, b) || a - b);
  return [...places.map((at) => values[at] as number), ...nulls];
}

/** Whether a cell reads as holding `find`, which is in lower case. */
export function holdsText(cell: unknown, find: string): boolean {
  return find !== "" && formatCell(cell).toLowerCase().includes(find);
}

const NUMBERS = new Set([
  "INT2",
  "INT4",
  "INT8",
  "FLOAT4",
  "FLOAT8",
  "NUMERIC",
  "INT64",
  "FLOAT64",
  "BIGNUMERIC",
]);

const TIMES = new Set(["DATE", "TIME", "TIMESTAMP", "TIMESTAMPTZ", "DATETIME"]);

/** Reads each value once, not once per comparison, and compares them by place. */
type Comparing = (values: unknown[]) => (a: number, b: number) => number;

/** An array's type, as PostgreSQL's driver names it and as BigQuery's does. */
const ARRAY = /^(?:(.+)\[\]|ARRAY<(.+)>)$/;

function comparing(typeName: string): Comparing {
  const array = ARRAY.exec(typeName);
  if (array) return comparingArrays(array[1] ?? array[2] ?? "");
  if (typeName === "INTERVAL") return by(readInterval, compareIntervals);
  if (NUMBERS.has(typeName)) return by(readNumber, compareNumbers);
  if (TIMES.has(typeName)) return by(readTime, compareTimes);
  return by(readOther, compareOthers);
}

function by<K>(read: (value: unknown) => K, compare: (a: K, b: K) => number): Comparing {
  return (values) => {
    const keys = values.map(read);
    return (a, b) => compare(keys[a] as K, keys[b] as K);
  };
}

type NumberKey = { near: number; digits: string };

/** A number JSON would round crosses as text, so the text decides what a float cannot. */
function readNumber(value: unknown): NumberKey {
  const digits = formatCell(value);
  // How Rust writes an infinite float.
  const near = Number(digits.replace(/^(-?)inf$/, "$1Infinity"));
  return { near, digits };
}

function compareNumbers(a: NumberKey, b: NumberKey): number {
  // NaN above every number, as PostgreSQL sorts it.
  if (Number.isNaN(a.near) || Number.isNaN(b.near)) {
    return Number(Number.isNaN(a.near)) - Number(Number.isNaN(b.near));
  }
  if (a.near !== b.near) return a.near < b.near ? -1 : 1;
  return a.digits === b.digits ? 0 : compareDigits(a.digits, b.digits);
}

const DECIMAL = /^(-?\d+)(?:\.(\d+))?$/;

function compareDigits(a: string, b: string): number {
  const [x, y] = [DECIMAL.exec(a), DECIMAL.exec(b)];
  if (!x || !y) return 0;
  const places = Math.max(x[2]?.length ?? 0, y[2]?.length ?? 0);
  const whole = (parts: RegExpExecArray) =>
    BigInt((parts[1] ?? "") + (parts[2] ?? "").padEnd(places, "0"));
  const difference = whole(x) - whole(y);
  return difference < 0n ? -1 : difference > 0n ? 1 : 0;
}

type TimeKey = { year: number; rest: string };

/** A date, a time of day, or both, the hour unpadded and a year before 1 marked BC. */
const TIME = /^(?:(\d+)-(\d{2}-\d{2}))?(?:[ T]?(\d{1,2})(:\d{2}:\d{2}(?:\.\d+)?))?.*?( BC)?$/;

/** The year apart, since one past 9999 or before 1 does not sort as text. */
function readTime(value: unknown): TimeKey {
  const text = formatCell(value);
  if (text === "infinity") return { year: Infinity, rest: "" };
  if (text === "-infinity") return { year: -Infinity, rest: "" };
  const [, year = "0", day = "", hour = "", clock = "", bc] = TIME.exec(text) ?? [];
  return {
    year: bc ? 1 - Number(year) : Number(year),
    rest: `${day} ${hour.padStart(2, "0")}${clock}`,
  };
}

function compareTimes(a: TimeKey, b: TimeKey): number {
  if (a.year !== b.year) return a.year < b.year ? -1 : 1;
  return a.rest === b.rest ? 0 : a.rest < b.rest ? -1 : 1;
}

/** `Y-M D H:M:S.F`, unpadded, each of the three with a sign of its own. */
const INTERVAL = /^(-?)(\d+)-(\d+) (-?\d+) (-?)(\d+):(\d+):(\d+)(?:\.(\d{1,9}))?$/;

/**
 * An interval in nanoseconds, a month as 30 days, which is how BigQuery orders
 * them. PostgreSQL's never cross, so any other text is one placeholder.
 */
function readInterval(value: unknown): bigint {
  const parts = INTERVAL.exec(formatCell(value));
  if (!parts) return 0n;
  const [, before = "", years, months, days, back = "", hours, minutes, seconds, fraction = ""] =
    parts;
  const wholeDays =
    Number(`${before}1`) * (Number(years) * 12 + Number(months)) * 30 + Number(days);
  const clock = (Number(hours) * 60 + Number(minutes)) * 60 + Number(seconds);
  const nanoseconds = BigInt(clock) * 1_000_000_000n + BigInt(fraction.padEnd(9, "0"));
  return BigInt(wholeDays) * 86_400_000_000_000n + (back === "" ? nanoseconds : -nanoseconds);
}

function compareIntervals(a: bigint, b: bigint): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/**
 * Element by element, a NULL after any value and the shorter of two that agree
 * first, as PostgreSQL orders arrays. One that crossed as text comes last.
 */
function comparingArrays(elementType: string): Comparing {
  // A document may be an array itself, which is not a dimension of this one.
  const depth = elementType === "JSON" || elementType === "JSONB" ? 0 : Infinity;
  return (values) => {
    const elements: unknown[] = [];
    // Where each array's elements lie among all of them, so each is read once.
    const spans = values.map((value) => {
      if (!Array.isArray(value)) return null;
      const start = elements.length;
      for (const element of value.flat(depth)) elements.push(element);
      return { start, length: elements.length - start };
    });
    const order = comparing(elementType)(elements);
    const others = by(readOther, compareOthers)(values);
    return (a, b) => {
      const [x, y] = [spans[a], spans[b]];
      if (!x || !y) return x ? -1 : y ? 1 : others(a, b);
      for (let at = 0; at < Math.min(x.length, y.length); at++) {
        const [i, j] = [x.start + at, y.start + at];
        const nulls = Number(elements[i] === null) - Number(elements[j] === null);
        const difference = nulls || (elements[i] === null ? 0 : order(i, j));
        if (difference !== 0) return difference;
      }
      return x.length - y.length;
    };
  };
}

/** Text in the order the reader's language gives it, not by code point. */
const collator = new Intl.Collator();

/** A number a document holds is compared as one, and comes before any text. */
function readOther(value: unknown): number | string {
  return typeof value === "number" ? value : formatCell(value);
}

function compareOthers(a: number | string, b: number | string): number {
  if (typeof a === "number") return typeof b === "number" ? a - b : -1;
  return typeof b === "number" ? 1 : collator.compare(a, b);
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;
  const fc = await import("fast-check");

  /** The values of one column, sorted. */
  function sorted(type_name: string, values: unknown[], descending = false): unknown[] {
    const result: QueryResult = {
      columns: [{ name: "c", type_name, instant: false }],
      rows: values.map((value) => [value]),
      truncated: false,
      elapsed_ms: 1,
    };
    return sortedOrder(result, { column: 0, descending }).map((at) => values[at]);
  }

  describe("nextSort", () => {
    it("goes up, down, and back to the order the rows came in", () => {
      const up = nextSort(null, 1);
      expect(up).toEqual({ column: 1, descending: false });
      const down = nextSort(up, 1);
      expect(down).toEqual({ column: 1, descending: true });
      expect(nextSort(down, 1)).toBeNull();
      expect(nextSort(down, 0)).toEqual({ column: 0, descending: false });
    });
  });

  describe("sortedOrder", () => {
    it("sorts a number sent as text by its value, to the last digit", () => {
      expect(sorted("NUMERIC", ["10", "9.5", "-2", "0.10", "0.1"])).toEqual([
        "-2",
        "0.10",
        "0.1",
        "9.5",
        "10",
      ]);
      // Both are the same float.
      expect(sorted("INT8", ["9007199254740993", "9007199254740992", 5])).toEqual([
        5,
        "9007199254740992",
        "9007199254740993",
      ]);
      const [less, more] = ["-0.10000000000000000002", "-0.10000000000000000001"];
      expect(sorted("BIGNUMERIC", [more, less])).toEqual([less, more]);
    });

    it("puts the infinities at the ends and NaN above them", () => {
      expect(sorted("FLOAT8", ["NaN", "inf", 1, "-inf"])).toEqual(["-inf", 1, "inf", "NaN"]);
      expect(sorted("NUMERIC", ["NaN", "Infinity", "1", "-Infinity"])).toEqual([
        "-Infinity",
        "1",
        "Infinity",
        "NaN",
      ]);
    });

    it("leaves digits in a text column as text", () => {
      expect(sorted("TEXT", ["10", "9"])).toEqual(["10", "9"]);
    });

    it("sorts text by letter rather than by case", () => {
      expect(sorted("STRING", ["banana", "Cherry", "apple"])).toEqual([
        "apple",
        "banana",
        "Cherry",
      ]);
    });

    it("sorts a time by its hour, which comes unpadded", () => {
      expect(sorted("TIME", ["10:00:00.0", "9:30:00.5", "9:30:00.25", "24:00:00"])).toEqual([
        "9:30:00.25",
        "9:30:00.5",
        "10:00:00.0",
        "24:00:00",
      ]);
      expect(
        sorted("TIMESTAMPTZ", [
          "2025-01-02 10:00:00.0 +00:00:00",
          "2025-01-02 9:00:00.0 +00:00:00",
        ]),
      ).toEqual(["2025-01-02 9:00:00.0 +00:00:00", "2025-01-02 10:00:00.0 +00:00:00"]);
      expect(sorted("DATETIME", ["2025-01-02T10:00:00", "2025-01-02T09:00:00.5"])).toEqual([
        "2025-01-02T09:00:00.5",
        "2025-01-02T10:00:00",
      ]);
    });

    it("sorts years before 1 and past 9999, and the infinities around them", () => {
      const inOrder = [
        "-infinity",
        "0044-03-15 BC",
        "0002-01-01 BC",
        "2025-01-02",
        "10000-01-01",
        "infinity",
      ];
      expect(sorted("DATE", [...inOrder].reverse())).toEqual(inOrder);
    });

    it("sorts an interval by how long it is", () => {
      const inOrder = [
        "-1-2 0 0:0:0",
        "0-0 -1 0:0:0",
        "0-0 0 -10:0:0",
        "0-0 0 -0:0:0.5",
        "0-0 0 0:0:0.25",
        "0-0 0 0:0:0.5",
        "0-0 9 0:0:0",
        "0-0 10 0:0:0",
        "0-1 0 0:0:0",
        "0-0 31 0:0:0",
      ];
      expect(sorted("INTERVAL", [...inOrder].reverse())).toEqual(inOrder);
      const clocks = ["0-0 0 0:0:1", "0-0 0 0:0:2", "0-0 0 0:1:0", "0-0 0 0:2:0", "0-0 0 1:0:0"];
      expect(sorted("INTERVAL", [...clocks].reverse())).toEqual(clocks);
      // As long as each other, so they stay as they came.
      const equal = ["0-0 30 0:0:0", "0-1 0 0:0:0", "0-0 0 720:0:0"];
      expect(sorted("INTERVAL", equal)).toEqual(equal);
    });

    it("sorts an array element by element, as its elements sort", () => {
      const inOrder = [[], [9], [9, 1], [9, null], [10], [null]];
      for (const type of ["INT4[]", "ARRAY<INT64>"]) {
        expect(sorted(type, [...inOrder].reverse())).toEqual(inOrder);
      }
      expect(sorted("NUMERIC[]", [["10"], ["9.5"]])).toEqual([["9.5"], ["10"]]);
      expect(sorted("TIME[]", [["10:00:00.0"], ["9:30:00.0"]])).toEqual([
        ["9:30:00.0"],
        ["10:00:00.0"],
      ]);
      expect(sorted("ARRAY<INTERVAL>", [["0-0 10 0:0:0"], ["0-0 9 0:0:0"]])).toEqual([
        ["0-0 9 0:0:0"],
        ["0-0 10 0:0:0"],
      ]);
    });

    it("sorts arrays of more dimensions, and puts one sent as text last", () => {
      const inOrder = [[[1, 9]], [[1, 10]], [[2, 0]], "[0:0]={1}"];
      expect(sorted("INT4[]", [...inOrder].reverse())).toEqual(inOrder);
      expect(sorted("JSONB[]", [[10], [[1]], [9]])).toEqual([[9], [10], [[1]]]);
    });

    it("keeps NULL last and equal rows as they came, in both directions", () => {
      const result: QueryResult = {
        columns: [
          { name: "n", type_name: "INT4", instant: false },
          // The same name again: the place says which is meant.
          { name: "n", type_name: "TEXT", instant: false },
        ],
        rows: [
          [2, "a"],
          [null, "b"],
          [1, "c"],
          [2, "d"],
        ],
        truncated: false,
        elapsed_ms: 1,
      };
      expect(sortedOrder(result, { column: 0, descending: false })).toEqual([2, 0, 3, 1]);
      expect(sortedOrder(result, { column: 0, descending: true })).toEqual([0, 3, 2, 1]);
      expect(sortedOrder(result, { column: 1, descending: true })).toEqual([3, 2, 1, 0]);
    });

    it("sorts the numbers documents hold as numbers", () => {
      expect(sorted("JSONB", ["b", 10, { a: 1 }, 9])).toEqual([9, 10, { a: 1 }, "b"]);
    });
  });

  describe("holdsText", () => {
    it("reads a cell as the grid writes it, whatever its case", () => {
      expect(holdsText("Ada Lovelace", "love")).toBe(true);
      expect(holdsText({ name: "Ada" }, '"name":"ada"')).toBe(true);
      expect(holdsText(null, "null")).toBe(true);
      expect(holdsText(1024, "02")).toBe(true);
      expect(holdsText("Ada", "grace")).toBe(false);
    });

    it("finds nothing when nothing is looked for", () => {
      expect(holdsText("Ada", "")).toBe(false);
    });
  });

  describe("sortedOrder, for any values", () => {
    const digits = (max: number) => fc.stringMatching(new RegExp(`^[0-9]{1,${max}}$`));
    const decimal = fc
      .tuple(fc.boolean(), digits(25), fc.option(digits(25)))
      .map(([negative, whole, fraction]) => ({
        text: `${negative ? "-" : ""}${whole}${fraction === null ? "" : `.${fraction}`}`,
        exact: BigInt(whole + (fraction ?? "").padEnd(25, "0")) * (negative ? -1n : 1n),
      }));

    it("orders numbers by their exact value, equal ones as they came", async () => {
      // Drawn from a few, so that a list often holds one value twice.
      const numbers = fc
        .uniqueArray(decimal, { minLength: 1, maxLength: 6 })
        .chain((few) => fc.array(fc.constantFrom(...few), { maxLength: 12 }));
      await fc.assert(
        fc.property(numbers, fc.boolean(), (values, descending) => {
          const expected = values
            .map((value, at) => ({ ...value, at }))
            .sort((a, b) => {
              const order = a.exact < b.exact ? -1 : a.exact > b.exact ? 1 : 0;
              return (descending ? -order : order) || a.at - b.at;
            });
          for (const type of ["NUMERIC", "BIGNUMERIC"]) {
            expect(
              sorted(
                type,
                values.map(({ text }) => text),
                descending,
              ),
            ).toEqual(expected.map(({ text }) => text));
          }
        }),
      );
    });

    it("orders intervals by their length", async () => {
      type Interval = { months: number; days: number; seconds: number; millis: number };
      const interval = fc.record<Interval>({
        months: fc.integer({ min: -30, max: 30 }),
        days: fc.integer({ min: -100, max: 100 }),
        seconds: fc.integer({ min: -100_000, max: 100_000 }),
        millis: fc.integer({ min: 0, max: 999 }),
      });
      const write = ({ months, days, seconds, millis }: Interval) => {
        const [m, s] = [Math.abs(months), Math.abs(seconds)];
        const clock = `${Math.floor(s / 3600)}:${Math.floor(s / 60) % 60}:${s % 60}`;
        const fraction = String(millis).padStart(3, "0");
        return (
          `${months < 0 ? "-" : ""}${Math.floor(m / 12)}-${m % 12} ${days} ` +
          `${seconds < 0 ? "-" : ""}${clock}.${fraction}`
        );
      };
      await fc.assert(
        fc.property(fc.array(interval, { maxLength: 8 }), (values) => {
          const lengths = new Map(
            values.map((value) => [
              write(value),
              (value.months * 30 + value.days) * 86_400_000 +
                value.seconds * 1000 +
                (value.seconds < 0 ? -value.millis : value.millis),
            ]),
          );
          const order = sorted("INTERVAL", values.map(write)).map((text) =>
            lengths.get(text as string),
          );
          expect(order).toEqual([...order].sort((a, b) => (a ?? 0) - (b ?? 0)));
        }),
      );
    });

    it("orders every numeric type by value, and text that only holds a number as text", () => {
      for (const type of [
        "INT2",
        "INT4",
        "INT8",
        "FLOAT4",
        "FLOAT8",
        "NUMERIC",
        "INT64",
        "FLOAT64",
        "BIGNUMERIC",
      ]) {
        expect(sorted(type, ["10", "9"]), type).toEqual(["9", "10"]);
      }
    });

    it("orders every type of time by the hour", () => {
      for (const type of ["TIMESTAMP", "TIMESTAMPTZ", "DATETIME"]) {
        const [nine, ten] = ["2025-01-02 9:00:00.0", "2025-01-02 10:00:00.0"];
        expect(sorted(type, [ten, nine]), type).toEqual([nine, ten]);
      }
    });

    it("orders a document array by its documents, for either type of document", () => {
      for (const type of ["JSON[]", "JSONB[]"]) {
        // Flattened, `[[2]]` would come before `[10]`.
        expect(sorted(type, [[[2]], [10]]), type).toEqual([[10], [[2]]]);
      }
    });

    it("puts a NULL inside an array after a value, wherever each came from", () => {
      expect(sorted("INT4[]", [[null], [-1], [null, 1], [0]])).toEqual([
        [-1],
        [0],
        [null],
        [null, 1],
      ]);
    });

    it("puts a document's numbers before its text, whichever came first", () => {
      expect(sorted("JSONB", ["a", 2, "10", 1])).toEqual([1, 2, "10", "a"]);
    });
  });
}
