import { useEffect, useEffectEvent, useRef, useState } from "react";
import type { QueryResult } from "../../bindings/QueryResult";
import { useFixedRows } from "../../lib/fixedRows";
import { holdsText } from "./arrange";
import { formatCell } from "./cell";
import { type CellPeekState, PEEK_DELAY_MS } from "./peek";
import type { Reveal } from "./ResultGrid";
import { type Cell, type GridSelection, holds, sameCell } from "./selection";

const ROW_HEIGHT = 28;

/**
 * The bar at the edge, so that the mark is not told by its tint alone. A
 * shadow rather than a border, which would move the cells off their columns.
 */
const MARKED = "bg-secondary/15 inset-shadow-[4px_0_0_var(--color-secondary)]";

/** What a grid needs to let a cell be written as well as read. */
export type GridEditing = {
  /** The text the reader has typed into a cell but not saved, if any. */
  pendingValue: (row: number, column: string) => string | null | undefined;
  onEdit: (row: number, column: string, value: string | null) => void;
  /** Classes for a row the reader has added or marked for removal. */
  rowClass?: (row: number) => string | undefined;
};

/**
 * Only the rows in view are rendered, so a scroll renders this component
 * alone and not the grid that measures the columns.
 */
export function GridRows({
  rows,
  columns,
  widths,
  scroller,
  selection,
  peek,
  editing,
  find,
  marked,
  reveal,
  onMenu,
  onFollow,
}: {
  rows: QueryResult["rows"];
  columns: QueryResult["columns"];
  widths: number[];
  scroller: HTMLDivElement | null;
  selection: GridSelection;
  peek: CellPeekState;
  editing?: GridEditing;
  /** In lower case: a cell that holds it is marked. */
  find: string;
  marked?: (row: number) => boolean;
  /** Scrolled to even when its row is already the selected one. */
  reveal: Reveal | null;
  onMenu: (cell: Cell, x: number, y: number) => void;
  /** Open what the cell's foreign key names. */
  onFollow?: (cell: Cell) => void;
}) {
  // State, not a ref, for the same reason as the scroller.
  const [list, setList] = useState<HTMLDivElement | null>(null);
  const shown = useFixedRows({
    scroller,
    list,
    count: rows.length,
    rowHeight: ROW_HEIGHT,
    overscan: 12,
    // The sticky header covers the top row.
    coveredTop: ROW_HEIGHT,
  });

  // Keep the row the arrows moved to in view.
  const keepInView = useEffectEvent((row: number) => shown.scrollToRow(row));
  const { focusRow } = selection;
  useEffect(() => {
    if (focusRow !== null) keepInView(focusRow);
  }, [focusRow]);
  useEffect(() => {
    if (reveal) keepInView(reveal.row);
  }, [reveal]);

  return (
    <div ref={setList} className="relative" style={{ height: shown.totalHeight }}>
      {shown.rows.map((item) => {
        const row = rows[item.index] ?? [];
        return (
          <div
            key={item.index}
            role="row"
            className={`hover:bg-base-200/60 absolute flex w-full items-center ${
              editing?.rowClass?.(item.index) ?? ""
            } ${marked?.(item.index) ? MARKED : ""}`}
            aria-current={marked?.(item.index) || undefined}
            style={{ height: ROW_HEIGHT, transform: `translateY(${item.start}px)` }}
          >
            {row.map((cell, column) => {
              const name = columns[column]?.name ?? "";
              const pending = editing?.pendingValue(item.index, name);
              const at = { row: item.index, column };
              return (
                <GridCell
                  key={column}
                  value={pending === undefined ? cell : pending}
                  column={name}
                  width={widths[column]}
                  selected={holds(selection.bounds, at)}
                  active={sameCell(selection.anchor, at)}
                  changed={pending !== undefined}
                  found={holdsText(cell, find)}
                  onPress={(stretch) => selection.press(at, stretch)}
                  onDrag={() => selection.dragOver(at)}
                  onMenu={(x, y) => onMenu(at, x, y)}
                  onFollow={onFollow && (() => onFollow(at))}
                  onEdit={editing ? (next) => editing.onEdit(item.index, name, next) : undefined}
                  describedBy={sameCell(peek.shown?.cell ?? null, at) ? peek.id : undefined}
                  onPeek={(anchor) => peek.open(at, anchor)}
                  onLeavePeek={peek.leave}
                />
              );
            })}
          </div>
        );
      })}
    </div>
  );
}

function GridCell({
  value,
  column,
  width,
  selected,
  active,
  changed,
  found,
  onPress,
  onDrag,
  onMenu,
  onFollow,
  onEdit,
  describedBy,
  onPeek,
  onLeavePeek,
}: {
  value: unknown;
  column: string;
  width: number | undefined;
  /** In the selected range. */
  selected: boolean;
  /** The one cell the range started at. */
  active: boolean;
  changed: boolean;
  /** It holds what the reader searches for. */
  found: boolean;
  onPress: (stretch: boolean) => void;
  onDrag: () => void;
  onMenu: (x: number, y: number) => void;
  onFollow?: () => void;
  onEdit?: (value: string | null) => void;
  /** The full view's id, while it shows this cell. */
  describedBy: string | undefined;
  onPeek: (anchor: DOMRect) => void;
  onLeavePeek: () => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const opening = useRef<number | undefined>(undefined);
  const text = formatCell(value);

  // A cell scrolled out of the virtual window must not open a view later.
  useEffect(() => () => window.clearTimeout(opening.current), []);

  function enter(cell: HTMLDivElement) {
    opening.current = window.setTimeout(() => {
      // Only what the cell cuts short, by its width or by the lines it runs
      // together. Read off the cell as it is now, not as it was entered.
      const cut = cell.scrollWidth > cell.clientWidth || cell.textContent.includes("\n");
      if (cut) onPeek(cell.getBoundingClientRect());
    }, PEEK_DELAY_MS);
  }

  function leave() {
    window.clearTimeout(opening.current);
    onLeavePeek();
  }

  if (draft !== null && onEdit) {
    return (
      <input
        // The header is not a label for it.
        aria-label={column}
        // eslint-disable-next-line jsx-a11y/no-autofocus
        autoFocus
        className="input input-xs shrink-0 rounded-none font-mono"
        style={{ width }}
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={() => setDraft(null)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            onEdit(draft);
            setDraft(null);
          }
          if (event.key === "Escape") setDraft(null);
          // NULL, as distinct from an empty string.
          if (event.key === "Backspace" && (event.metaKey || event.ctrlKey)) {
            event.preventDefault();
            onEdit(null);
            setDraft(null);
          }
        }}
      />
    );
  }

  return (
    <div
      role="gridcell"
      aria-selected={selected}
      data-active={active || undefined}
      data-found={found || undefined}
      aria-describedby={describedBy}
      onPointerDown={(event) => event.button === 0 && onPress(event.shiftKey)}
      onClick={(event) => event.metaKey && !event.shiftKey && onFollow?.()}
      onContextMenu={(event) => {
        event.preventDefault();
        onMenu(event.clientX, event.clientY);
      }}
      onDoubleClick={() => onEdit && setDraft(value === null ? "" : text)}
      onPointerEnter={(event) => {
        // The button, not only the drag having begun: one let go outside the
        // window sends no pointerup here.
        if (event.buttons & 1) onDrag();
        enter(event.currentTarget);
      }}
      onPointerLeave={leave}
      className={[
        "shrink-0 truncate px-3 py-1 select-none",
        selected ? "bg-primary/20" : found ? "bg-accent/20" : "",
        active ? "ring-primary ring-1" : "",
        changed ? "bg-warning/20" : "",
        value === null ? "text-faint italic" : "",
      ].join(" ")}
      style={{ width }}
    >
      {text}
    </div>
  );
}
