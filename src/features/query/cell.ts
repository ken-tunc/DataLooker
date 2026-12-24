import type { QueryResult } from "../../bindings/QueryResult";

/** A cell is JSON, so it can be anything. */
export function formatCell(value: unknown): string {
  if (value === null) return "NULL";
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return JSON.stringify(value) ?? "";
}

/**
 * A cell as its full view shows it: a document or an array indented, since
 * that is where one runs long. A string is left alone even if it reads as
 * JSON, because parsing it would round the numbers it spells out.
 */
export function formatCellInFull(value: unknown): string {
  if (value !== null && typeof value === "object") return JSON.stringify(value, null, 2);
  return formatCell(value);
}

/**
 * A point in time as both drivers send it, in UTC and in the notation of
 * Rust's `time`: `2025-01-02 1:00:00.5 +00:00:00`, the hour unpadded.
 */
const INSTANT =
  /^(\d{4})-(\d{2})-(\d{2}) (\d{1,2}):(\d{2}):(\d{2})(?:\.(\d+))? ([+-])(\d{2}):(\d{2}):(\d{2})$/;

/** `GMT`, `GMT+09:00`, or with seconds for a zone's local mean time. */
const OFFSET = /^GMT(?:([+-])(\d{2}):(\d{2})(?::(\d{2}))?)?$/;

const offsetFormats = new Map<string, Intl.DateTimeFormat>();

/** Seconds east of UTC, asked of `Intl`, which takes microseconds to answer. */
function readOffset(at: Date, timeZone: string): number | null {
  let format = offsetFormats.get(timeZone);
  if (!format) {
    format = new Intl.DateTimeFormat("en-US", { timeZone, timeZoneName: "longOffset" });
    offsetFormats.set(timeZone, format);
  }
  const name = format.formatToParts(at).find((part) => part.type === "timeZoneName")?.value;
  const parts = OFFSET.exec(name ?? "");
  if (!parts) return null;
  const [, sign, hours = "0", minutes = "0", seconds = "0"] = parts;
  return (sign === "-" ? -1 : 1) * (Number(hours) * 3600 + Number(minutes) * 60 + Number(seconds));
}

const DAY_MS = 86_400_000;

/** By zone and UTC day: the offset all day long, or "changes" for a day it changes on. */
const dayOffsets = new Map<string, Map<number, number | null | "changes">>();

/**
 * Seconds east of UTC in `timeZone` at `at`. Throws for a zone that does not
 * exist. A result can hold a million points on a few hundred days, so a day is
 * read once: no zone has ever changed its offset twice within one, so a day
 * that starts and ends on the same offset kept it.
 */
export function offsetAt(at: Date, timeZone: string): number | null {
  let days = dayOffsets.get(timeZone);
  if (!days) {
    days = new Map();
    dayOffsets.set(timeZone, days);
  }
  const day = Math.floor(at.getTime() / DAY_MS);
  let offset = days.get(day);
  if (offset === undefined) {
    const first = readOffset(new Date(day * DAY_MS), timeZone);
    const last = readOffset(new Date((day + 1) * DAY_MS - 1), timeZone);
    offset = first === last ? first : "changes";
    days.set(day, offset);
  }
  return offset === "changes" ? readOffset(at, timeZone) : offset;
}

const pad = (value: number, width = 2) => String(value).padStart(width, "0");

/**
 * A point in time as it reads in `timeZone`, written as PostgreSQL writes one:
 * `2025-01-02 10:00:00.5+09`. The offset stays, so the text still names the
 * same instant when it is copied or edited and cast back. Anything else, an
 * array's elements aside, is left as it came, and so is a point this cannot
 * place: a zone that does not exist, or a year outside 1 to 9999.
 */
export function inTimeZone(value: unknown, timeZone: string): unknown {
  if (Array.isArray(value)) return value.map((item) => inTimeZone(item, timeZone));
  if (typeof value !== "string") return value;
  const parts = INSTANT.exec(value);
  if (!parts) return value;
  const [, year, month, day, hour, minute, second, fraction = "", sign, oh, om, os] = parts;
  const sentOffset = (sign === "-" ? -1 : 1) * (Number(oh) * 3600 + Number(om) * 60 + Number(os));

  // Built field by field: `Date.UTC` reads a year below 100 as 19xx.
  const at = new Date(0);
  at.setUTCFullYear(Number(year), Number(month) - 1, Number(day));
  at.setUTCHours(Number(hour), Number(minute), Number(second) - sentOffset);

  let offset: number | null;
  try {
    offset = offsetAt(at, timeZone);
  } catch {
    return value;
  }
  if (offset === null) return value;
  // The wall clock in the zone, read off a date moved by its offset.
  const wall = new Date(at.getTime() + offset * 1000);
  const wallYear = wall.getUTCFullYear();
  if (Number.isNaN(wallYear) || wallYear < 1 || wallYear > 9999) return value;

  // The offset is whole seconds, so the fraction is the one that was sent.
  const digits = fraction.replace(/0+$/, "");
  const magnitude = Math.abs(offset);
  const offsetText =
    (offset < 0 ? "-" : "+") +
    pad(Math.floor(magnitude / 3600)) +
    (magnitude % 3600 === 0 ? "" : `:${pad(Math.floor((magnitude % 3600) / 60))}`) +
    (magnitude % 60 === 0 ? "" : `:${pad(magnitude % 60)}`);
  return (
    `${pad(wallYear, 4)}-${pad(wall.getUTCMonth() + 1)}-${pad(wall.getUTCDate())} ` +
    `${pad(wall.getUTCHours())}:${pad(wall.getUTCMinutes())}:${pad(wall.getUTCSeconds())}` +
    (digits === "" ? "" : `.${digits}`) +
    offsetText
  );
}

/** A result's rows with their points in time as they read in `timeZone`. */
export function rowsInTimeZone({ columns, rows }: QueryResult, timeZone: string): unknown[][] {
  if (!columns.some((column) => column.instant)) return rows;
  return rows.map((row) =>
    row.map((cell, column) => (columns[column]?.instant ? inTimeZone(cell, timeZone) : cell)),
  );
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;
  const fc = await import("fast-check");

  describe("formatCell", () => {
    it("shows NULL for a missing value", () => {
      expect(formatCell(null)).toBe("NULL");
    });

    it("leaves a string as it is, so a quoted one is not quoted twice", () => {
      expect(formatCell('say "hi"')).toBe('say "hi"');
      expect(formatCell("")).toBe("");
    });

    it("writes documents and arrays back as JSON", () => {
      expect(formatCell({ a: 1 })).toBe('{"a":1}');
      expect(formatCell([1, null, 3])).toBe("[1,null,3]");
    });

    it("prints numbers and booleans as they read in SQL", () => {
      expect(formatCell(42)).toBe("42");
      expect(formatCell(1.5)).toBe("1.5");
      expect(formatCell(true)).toBe("true");
    });
  });

  describe("formatCellInFull", () => {
    it("indents a document so that its nesting shows", () => {
      expect(formatCellInFull({ a: [1] })).toBe('{\n  "a": [\n    1\n  ]\n}');
    });

    it("leaves a string that reads as JSON as it came", () => {
      expect(formatCellInFull('{"id": 12345678901234567890}')).toBe('{"id": 12345678901234567890}');
    });
  });

  describe("inTimeZone", () => {
    const sent = "2025-01-02 10:00:00.123456 +00:00:00";

    it("writes a point in UTC the way PostgreSQL does", () => {
      expect(inTimeZone("2025-01-02 1:00:00.0 +00:00:00", "UTC")).toBe("2025-01-02 01:00:00+00");
      expect(inTimeZone(sent, "UTC")).toBe("2025-01-02 10:00:00.123456+00");
    });

    it("moves a point into the zone and says which offset it took", () => {
      expect(inTimeZone(sent, "Asia/Tokyo")).toBe("2025-01-02 19:00:00.123456+09");
      expect(inTimeZone(sent, "Asia/Kolkata")).toBe("2025-01-02 15:30:00.123456+05:30");
      expect(inTimeZone("2025-12-31 20:00:00.0 +00:00:00", "Asia/Tokyo")).toBe(
        "2026-01-01 05:00:00+09",
      );
    });

    it("takes the offset in force at that point, not now", () => {
      expect(inTimeZone(sent, "America/New_York")).toBe("2025-01-02 05:00:00.123456-05");
      expect(inTimeZone("2025-07-01 12:00:00.0 +00:00:00", "America/New_York")).toBe(
        "2025-07-01 08:00:00-04",
      );
      // Before standard time, a zone kept its city's own clock.
      expect(inTimeZone("1880-01-01 0:00:00.0 +00:00:00", "Asia/Tokyo")).toBe(
        "1880-01-01 09:18:59+09:18:59",
      );
    });

    it("reads the offset a point was sent with", () => {
      expect(inTimeZone("2025-01-02 19:00:00.0 +09:00:00", "UTC")).toBe("2025-01-02 10:00:00+00");
    });

    it("keeps an early year as it is", () => {
      expect(inTimeZone("0050-03-01 0:00:00.0 +00:00:00", "UTC")).toBe("0050-03-01 00:00:00+00");
    });

    it("moves each element of an array", () => {
      expect(inTimeZone([sent, null], "Asia/Tokyo")).toEqual([
        "2025-01-02 19:00:00.123456+09",
        null,
      ]);
    });

    it("leaves what is not a point, or cannot be placed, as it came", () => {
      for (const value of [null, 42, "soon", "<decode error: out of range>"]) {
        expect(inTimeZone(value, "Asia/Tokyo")).toBe(value);
      }
      expect(inTimeZone(sent, "Mars/Olympus_Mons")).toBe(sent);
    });
  });

  describe("inTimeZone, for any point", () => {
    const zones = ["UTC", "Asia/Tokyo", "Asia/Kathmandu", "America/St_Johns", "Pacific/Apia"];
    const sent = (at: Date) => at.toISOString().replace("T", " ").replace("Z", " +00:00:00");

    it("names the same instant in every zone", async () => {
      // Until 1972 Liberia's offset had seconds, which `Date` does not read.
      const point = fc.date({
        min: new Date("1973-01-01T00:00:00Z"),
        max: new Date("9998-12-31T00:00:00Z"),
        noInvalidDate: true,
      });
      await fc.assert(
        fc.property(point, fc.constantFrom(...zones), (at, zone) => {
          const [date, time] = String(inTimeZone(sent(at), zone)).split(" ");
          const iso = `${date}T${time}`.replace(/([+-]\d{2})$/, "$1:00");
          expect(new Date(iso).getTime()).toBe(at.getTime());
        }),
      );
    });

    it("reads any offset a point was sent with", () => {
      expect(inTimeZone("2025-01-02 10:00:00.0 -03:30:20", "UTC")).toBe("2025-01-02 13:30:20+00");
    });

    it("leaves a point that falls outside years 1 to 9999 in the zone as it came", () => {
      const first = "0001-01-01 0:00:00.0 +00:00:00";
      const last = "9999-12-31 23:00:00.0 +00:00:00";
      expect(inTimeZone(first, "UTC")).toBe("0001-01-01 00:00:00+00");
      expect(inTimeZone(first, "America/New_York")).toBe(first);
      expect(inTimeZone(last, "UTC")).toBe("9999-12-31 23:00:00+00");
      expect(inTimeZone(last, "Asia/Tokyo")).toBe(last);
    });

    it("drops the zeros at the end of a fraction and no others", () => {
      expect(inTimeZone("2025-01-02 1:00:00.10500 +00:00:00", "UTC")).toBe(
        "2025-01-02 01:00:00.105+00",
      );
    });

    it("leaves text that only holds a point as it came", () => {
      const point = "2025-01-02 1:00:00.0 +00:00:00";
      for (const text of [`at ${point}`, `${point} or so`]) {
        expect(inTimeZone(text, "Asia/Tokyo")).toBe(text);
      }
    });
  });

  describe("offsetAt", () => {
    it("is the offset at that moment, on a day the clocks change too", async () => {
      const changes = [
        ["America/New_York", "2025-03-09"],
        ["America/New_York", "2025-11-02"],
        ["Australia/Lord_Howe", "2025-04-05"],
        // Samoa went to the other side of the date line.
        ["Pacific/Apia", "2011-12-30"],
        // Tokyo left its city's own clock.
        ["Asia/Tokyo", "1887-12-31"],
      ] as const;
      // The day before and the one after as well.
      const within = fc.integer({ min: -DAY_MS, max: 2 * DAY_MS });
      await fc.assert(
        fc.property(fc.constantFrom(...changes), within, ([zone, day], ms) => {
          const at = new Date(Date.parse(`${day}T00:00:00Z`) + ms);
          expect(offsetAt(at, zone)).toBe(readOffset(at, zone));
        }),
      );
    });

    it("moves at the second the clocks do", () => {
      const before = Date.parse("2025-03-09T07:00:00Z") - 1;
      expect(offsetAt(new Date(before), "America/New_York")).toBe(-5 * 3600);
      expect(offsetAt(new Date(before + 1), "America/New_York")).toBe(-4 * 3600);
    });
  });

  describe("rowsInTimeZone", () => {
    it("moves the columns that hold points, and no other", () => {
      const point = "2025-01-02 1:00:00.0 +00:00:00";
      const result: QueryResult = {
        columns: [
          { name: "at", type_name: "TIMESTAMPTZ", instant: true },
          { name: "note", type_name: "TEXT", instant: false },
        ],
        rows: [[point, point]],
        truncated: false,
        elapsed_ms: 1,
      };
      expect(rowsInTimeZone(result, "Asia/Tokyo")).toEqual([["2025-01-02 10:00:00+09", point]]);
    });
  });
}
