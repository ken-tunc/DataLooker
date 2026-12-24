import { type KeyboardEvent, useEffect, useEffectEvent, useState } from "react";
import type { CellsSource } from "../../bindings/CellsSource";
import type { QueryResult } from "../../bindings/QueryResult";
import { useToast } from "../../components/useToast";
import { insertStatement, saveTextFile, shareCells } from "../../lib/commands";
import { describeError } from "../../lib/invoke";
import { useDriver, useTimeZone } from "../connections/hooks";
import type { ColumnSort } from "./arrange";
import { CellPeek } from "./CellPeek";
import { formatCell, formatCellInFull, rowsInTimeZone } from "./cell";
import { useColumnWidths } from "./columnWidths";
import { type Block, toCsv, toJson, toMarkdown, toTsv } from "./export";
import { GridHeader } from "./GridHeader";
import { GridMenu, type MenuItem } from "./GridMenu";
import { type GridEditing, GridRows } from "./GridRows";
import { useCellPeek } from "./peek";
import type { GridRelations, Related } from "./relations";
import { type Bounds, type Cell, sameCell, useGridSelection } from "./selection";

type CopyFormat = "tsv" | "headers" | "markdown" | "json";

/** The rows of `result` a reader has sorted or searched, and in which order. */
export type Arrangement = {
  /** Another whenever the rows are others or in another order. */
  key: string;
  /** Every row, as the connection's zone reads it. */
  all: unknown[][];
  /** Those shown. */
  rows: unknown[][];
  /** What was searched for, in lower case; empty for nothing. */
  find: string;
  /** Whether an agent marked the row shown at a place. */
  marked?: (row: number) => boolean;
};

/** A row to select and bring into view, again for each new object. */
export type Reveal = { row: number };

type Props = {
  result: QueryResult;
  /** Set together: a grid whose columns sort says so in its headers. */
  sort?: ColumnSort | null;
  onSortColumn?: (column: number) => void;
  /** Not with `editing`, which names a row by its place in `result`. */
  arrangement?: Arrangement;
  editing?: GridEditing;
  /** Whether the reader is adding the row, so that the table does not hold it. */
  isNew?: (row: number) => boolean;
  /** Where the rows' foreign keys lead, if they are one table's. */
  relations?: GridRelations;
  /** Told which row holds the selected cell, for whatever acts on a row. */
  onSelectRow?: (row: number | null) => void;
  /** Whose zone points in time are shown in. */
  connectionId: string;
  /** The table the rows are, if they are one table's. */
  table?: { schema: string; table: string };
  /** The point in UTC the table was read as of, or null for now. */
  asOf?: string | null;
  /** The statement the rows answer, if they are not a table's. */
  statement?: string;
  reveal?: Reveal | null;
  /** What a saved file is called unless the reader says otherwise. */
  fileName?: string;
};

export function ResultGrid({
  result,
  sort,
  onSortColumn,
  arrangement,
  editing,
  isNew,
  relations,
  onSelectRow,
  connectionId,
  table,
  asOf = null,
  statement,
  reveal = null,
  fileName = "result",
}: Props) {
  // State, not a ref: React attaches a parent's ref after its children's
  // effects have run, so the virtualizer would measure nothing.
  const [scroller, setScroller] = useState<HTMLDivElement | null>(null);
  const [menu, setMenu] = useState<{ cell: Cell; x: number; y: number } | null>(null);
  const { show } = useToast();
  const timeZone = useTimeZone(connectionId);
  // Only PostgreSQL's INSERT is written.
  const insertInto = useDriver(connectionId) === "postgres" ? table : undefined;

  // Everything the grid shows, measures and copies is the rows as the zone
  // reads them. A pending edit is shown as it was typed.
  const all = arrangement?.all ?? rowsInTimeZone(result, timeZone);
  const rows = arrangement?.rows ?? all;
  const order = arrangement?.key ?? "";
  const last = { row: rows.length - 1, column: result.columns.length - 1 };

  const selection = useGridSelection(order, onSelectRow);
  const peek = useCellPeek(result, order);
  const { widths, startResize, reset } = useColumnWidths(
    result.columns,
    // Not the rows shown, or the columns would move under each letter typed.
    all,
  );

  // From the top: how far the reader had scrolled says nothing in another order.
  const toTop = useEffectEvent(() => {
    scroller?.scrollTo({ top: 0 });
  });
  useEffect(() => toTop(), [order]);

  // After the effect above, which a new order runs too.
  const bringForward = useEffectEvent(({ row }: Reveal) => {
    selection.select({ row, column: 0 });
  });
  useEffect(() => {
    if (reveal) bringForward(reveal);
  }, [reveal]);

  function valueAt({ row, column }: Cell): unknown {
    const pending = editing?.pendingValue(row, result.columns[column]?.name ?? "");
    return pending === undefined ? rows[row]?.[column] : pending;
  }

  function rowAsShown(row: number): unknown[] {
    return result.columns.map((_, column) => valueAt({ row, column }));
  }

  function referencedBy(cell: Cell): Related[] {
    const column = result.columns[cell.column]?.name;
    if (!relations || column === undefined) return [];
    return relations.referenced(rowAsShown(cell.row), column);
  }

  /** The first, where a column is in several keys: the menu lists them all. */
  function follow(cell: Cell) {
    referencedBy(cell)[0]?.open();
  }

  /** The cells a range holds as the grid shows them, or all of them. */
  function blockOf(range: Bounds | null): Block {
    const { top, bottom, left, right } = range ?? {
      top: 0,
      bottom: last.row,
      left: 0,
      right: last.column,
    };
    const columnIndexes = result.columns.map((_, index) => index).slice(left, right + 1);
    const cells = rows.slice(top, bottom + 1).map((_, offset) => top + offset);
    return {
      columns: result.columns.slice(left, right + 1),
      rows: cells.map((row) => columnIndexes.map((column) => valueAt({ row, column }))),
      typed: cells.map((row) =>
        columnIndexes.map(
          (column) => editing?.pendingValue(row, result.columns[column]?.name ?? "") !== undefined,
        ),
      ),
    };
  }

  const notCopied = (error: unknown) => show(`Not copied: ${describeError(error)}`, "error");

  function copy(format: CopyFormat) {
    if (!selection.bounds) return;
    const part = blockOf(selection.bounds);
    const only = part.rows.length === 1 && part.columns.length === 1;
    const text = {
      // One cell as the grid writes it, NULL included.
      tsv: () => (only ? formatCell(part.rows[0]?.[0] ?? null) : toTsv(part, false)),
      headers: () => toTsv(part, true),
      markdown: () => toMarkdown(part),
      json: () => toJson(part),
    }[format]();
    navigator.clipboard.writeText(text).catch(notCopied);
  }

  function copyInsert(into: { schema: string; table: string }) {
    if (!selection.bounds) return;
    const { columns, rows: cells, typed = [] } = blockOf(selection.bounds);
    // Handed over before it is written: WebKit lets a page copy only while it
    // answers the reader's click, which waiting for the backend would outlast.
    const text = insertStatement({ ...into, columns, rows: cells, typed }).then(
      (sql) => new Blob([sql], { type: "text/plain" }),
    );
    // The backend's own reason, where the clipboard would only say it got nothing.
    Promise.all([
      text,
      navigator.clipboard.write([new ClipboardItem({ "text/plain": text })]),
    ]).catch(notCopied);
  }

  const source: CellsSource | null = table
    ? { kind: "table", ...table, as_of: asOf }
    : statement === undefined
      ? null
      : { kind: "statement", sql: statement };

  async function share(from: CellsSource) {
    if (!selection.bounds) return;
    const { top } = selection.bounds;
    const { columns, rows: cells, typed } = blockOf(selection.bounds);
    const unsaved =
      typed?.some((row, offset) => row.includes(true) || isNew?.(top + offset)) ?? false;
    try {
      await shareCells({
        connection_id: connectionId,
        source: from,
        columns,
        rows: cells,
        unsaved,
      });
    } catch (error) {
      show(`Not shared: ${describeError(error)}`, "error");
      return;
    }
    const count = `${cells.length} ${cells.length === 1 ? "row" : "rows"}`;
    show(`Shared ${count} with agents. Ask yours about what you shared.`, "success");
  }

  async function save(extension: "csv" | "json") {
    const saved = blockOf(null);
    const written = extension === "csv" ? toCsv : toJson;
    let file: string | null;
    try {
      // Written in here: a result can be longer than a string may be.
      file = await saveTextFile(fileName, extension, written(saved));
    } catch (error) {
      show(`${fileName}.${extension} was not saved: ${describeError(error)}`, "error");
      return;
    }
    if (file === null) return;
    const count = `${saved.rows.length} ${saved.rows.length === 1 ? "row" : "rows"}`;
    if (arrangement && arrangement.find !== "") {
      show(`Saved ${count} to ${file} — only those the search finds.`, "info");
    } else if (result.truncated) {
      show(`Saved ${count} to ${file} — only the rows shown, not all there are.`, "info");
    } else {
      show(`Saved ${count} to ${file}.`, "success");
    }
  }

  /** Of the cell under the pointer, which need not be where the range starts. */
  function relatedItems(cell: Cell): MenuItem[] {
    const section = (heading: string, related: Related[], keys?: string): MenuItem[] =>
      related.length === 0
        ? []
        : [
            { heading },
            ...related.map(({ label, open }, index) => ({
              label,
              keys: index === 0 ? keys : undefined,
              run: open,
            })),
          ];
    const items = [
      // The keys act on the cell the range starts at.
      ...section(
        "References",
        referencedBy(cell),
        sameCell(selection.anchor, cell) ? "⇧⌘D" : undefined,
      ),
      ...section("Referenced by", relations?.referencing(rowAsShown(cell.row)) ?? []),
    ];
    return items.length === 0 ? [] : ["divider", ...items];
  }

  const menuItems = (cell: Cell): MenuItem[] => [
    { label: "Copy", keys: "⌘C", run: () => copy("tsv") },
    { label: "Copy with headers", run: () => copy("headers") },
    { label: "Copy as Markdown", run: () => copy("markdown") },
    { label: "Copy as JSON", run: () => copy("json") },
    ...(insertInto ? [{ label: "Copy as INSERT", run: () => copyInsert(insertInto) }] : []),
    ...(source
      ? ["divider" as const, { label: "Share with agents", run: () => void share(source) }]
      : []),
    "divider",
    { label: "Save all as CSV…", run: () => void save("csv") },
    { label: "Save all as JSON…", run: () => void save("json") },
    ...relatedItems(cell),
  ];

  function openMenu(cell: Cell, x: number, y: number) {
    selection.selectForMenu(cell);
    setMenu({ cell, x, y });
  }

  /** Space shows the selected cell in full, as Quick Look opens a file. */
  function togglePeek(anchor: Cell) {
    const cell = scroller?.querySelector('[role="gridcell"][data-active]');
    if (sameCell(peek.shown?.cell ?? null, anchor)) peek.close();
    else if (cell) peek.open(anchor, cell.getBoundingClientRect());
  }

  function handleGridKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    // A cell being edited keeps its keys: spaces, the caret and copying text.
    if (event.target !== event.currentTarget) return;
    if (selection.navigate(event, last)) {
      event.preventDefault();
      return;
    }
    if (!selection.anchor) return;
    if (event.key === " ") {
      event.preventDefault();
      togglePeek(selection.anchor);
      return;
    }
    if (event.key.toLowerCase() === "d" && event.shiftKey && event.metaKey) {
      event.preventDefault();
      follow(selection.anchor);
      return;
    }
    if (event.key === "c" && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      copy("tsv");
    }
  }

  const total = widths.reduce((sum, width) => sum + width, 0);

  return (
    <>
      {/* The grid takes focus so that arrows and copy reach it without a control
        inside every cell. */}
      <div
        ref={setScroller}
        className="hairline h-full overflow-auto rounded-box border font-mono text-sm outline-none"
        tabIndex={0}
        role="grid"
        aria-multiselectable
        onKeyDown={handleGridKeyDown}
        // The full view is placed against a cell that scrolling moves.
        onScroll={() => peek.shown && peek.close()}
      >
        {/* The rows are as wide as their columns; the header keeps its background
          across the rest of the pane. */}
        <div className="min-w-full" style={{ width: total }}>
          <GridHeader
            columns={result.columns}
            widths={widths}
            references={relations?.references}
            sort={sort}
            onSort={onSortColumn}
            onResizeStart={startResize}
            onResizeReset={reset}
          />
          <GridRows
            rows={rows}
            columns={result.columns}
            widths={widths}
            scroller={scroller}
            selection={selection}
            peek={peek}
            editing={editing}
            find={arrangement?.find ?? ""}
            marked={arrangement?.marked}
            reveal={reveal}
            onMenu={openMenu}
            onFollow={relations && follow}
          />
        </div>
      </div>
      {peek.shown && (
        <CellPeek
          peek={peek}
          anchor={peek.shown.anchor}
          text={formatCellInFull(valueAt(peek.shown.cell))}
        />
      )}
      {menu && (
        <GridMenu
          at={menu}
          items={menuItems(menu.cell)}
          onClose={() => {
            setMenu(null);
            scroller?.focus();
          }}
        />
      )}
    </>
  );
}
