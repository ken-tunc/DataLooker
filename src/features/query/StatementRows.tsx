import { type KeyboardEvent, useDeferredValue, useRef, useState } from "react";
import type { Mark } from "../../bindings/Mark";
import type { QueryResult } from "../../bindings/QueryResult";
import { useTimeZone } from "../connections/hooks";
import { type ColumnSort, holdsText, nextSort, sortedOrder } from "./arrange";
import { rowsInTimeZone } from "./cell";
import { type Reveal, ResultGrid } from "./ResultGrid";

// Each of the hooks below holds one step of arranging the rows, which can be
// hundreds of thousands. The React Compiler keeps what a hook returns apart;
// worked out in the component, the steps would be kept as one and all done
// again on every letter of a search.

/** As the grid shows them, so that what is read there is what is found. */
function useRowsAsShown(result: QueryResult, connectionId: string): unknown[][] {
  const timeZone = useTimeZone(connectionId);
  return rowsInTimeZone(result, timeZone);
}

/** The places of `result`'s rows as the reader has sorted them, null until they do. */
function useSort(result: QueryResult) {
  const [sort, setSort] = useState<ColumnSort | null>(null);
  const order = sort && sortedOrder(result, sort);
  return { sort, order, sortBy: (column: number) => setSort(nextSort(sort, column)) };
}

/** Which of `all` the reader's search finds, in `sorted` order if there is one. */
function useSearch(all: unknown[][], sorted: number[] | null) {
  const [search, setSearch] = useState("");
  // The field keeps up with the typing while many rows are read behind it.
  const find = useDeferredValue(search).toLowerCase();
  const order = sorted ?? all.map((_, at) => at);
  const places =
    find === "" ? order : order.filter((at) => all[at]?.some((cell) => holdsText(cell, find)));
  const rows = places.map((at) => all[at] ?? []);
  return { search, setSearch, find, places, rows };
}

/**
 * A statement's rows, sorted and searched where they are: all of them are
 * here, and running the statement again could change something, or on BigQuery
 * be billed again.
 */
export function StatementRows({
  result,
  connectionId,
  statement,
  marks = [],
}: {
  result: QueryResult;
  connectionId: string;
  /** What the rows answer. */
  statement: string | undefined;
  /** The rows an agent points at, by their place in `result`. */
  marks?: Mark[];
}) {
  const pane = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const all = useRowsAsShown(result, connectionId);
  const { sort, order, sortBy } = useSort(result);
  const { search, setSearch, find, places, rows } = useSearch(all, order);
  const timeZone = useTimeZone(connectionId);
  const [asked, setAsked] = useState<{ place: number } | null>(null);
  const [reveal, setReveal] = useState<Reveal | null>(null);

  const marked = new Set(marks.flatMap((mark) => mark.rows));

  // A row the search leaves out is there to go to only once the cleared search
  // has been drawn, which is deferred.
  const askedRow = asked ? places.indexOf(asked.place) : -1;
  if (asked && askedRow >= 0) {
    setAsked(null);
    setReveal({ row: askedRow });
  }

  function goTo(mark: Mark) {
    const [place] = mark.rows;
    if (place === undefined) return;
    if (!places.includes(place)) setSearch("");
    setAsked({ place });
  }

  function focusGrid() {
    pane.current?.querySelector<HTMLElement>('[role="grid"]')?.focus();
  }

  function handleKeyDown(event: KeyboardEvent) {
    // ⇧⌘F formats the statement, and ⌃⌘F is the menu's, for full screen.
    if (event.key !== "f" || !event.metaKey || event.shiftKey || event.ctrlKey) return;
    event.preventDefault();
    input.current?.select();
  }

  function handleSearchKeyDown(event: KeyboardEvent) {
    // Enter and Escape are the input method's until it is done. WebKit ends the
    // composition before the key that ended it, which only its code 229 tells.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "Escape") setSearch("");
    if (event.key === "Escape" || event.key === "Enter") {
      event.preventDefault();
      focusGrid();
    }
  }

  return (
    <div ref={pane} className="flex h-full min-h-0 flex-col gap-2" onKeyDown={handleKeyDown}>
      {marks.length > 0 && <Marks marks={marks} onGoTo={goTo} />}
      {all.length > 0 && (
        <div className="flex shrink-0 items-center gap-3">
          <input
            ref={input}
            type="search"
            className="input input-sm w-64"
            aria-label="Search the rows"
            placeholder="Search the rows"
            title="Search the rows (⌘F)"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            onKeyDown={handleSearchKeyDown}
          />
          {/* Rendered throughout: a live region that appears with its text is not announced. */}
          <span role="status" className="text-muted text-sm tabular-nums">
            {find !== "" && `${rows.length} of ${all.length} rows`}
          </span>
        </div>
      )}
      <div className="min-h-0 flex-1">
        <ResultGrid
          result={result}
          connectionId={connectionId}
          statement={statement}
          reveal={reveal}
          sort={sort}
          onSortColumn={sortBy}
          arrangement={{
            // A search reads the times as the zone writes them, so another zone
            // may find other rows.
            key: JSON.stringify([sort, find, find === "" ? null : timeZone]),
            all,
            rows,
            find,
            marked: (row) => marked.has(places[row] ?? -1),
          }}
        />
      </div>
    </div>
  );
}

/** Why each marked row matters; choosing one goes to the first it marks. */
function Marks({ marks, onGoTo }: { marks: Mark[]; onGoTo: (mark: Mark) => void }) {
  return (
    <ul aria-label="Marked rows" className="max-h-32 shrink-0 overflow-y-auto">
      {marks.map((mark, index) => (
        <li key={index}>
          <button
            type="button"
            className="hover:bg-base-200 border-secondary flex w-full cursor-pointer gap-2 border-l-4 px-2 py-1 text-left text-sm"
            onClick={() => onGoTo(mark)}
          >
            <span className="grow">{mark.note}</span>
            <span className="text-muted shrink-0 tabular-nums">
              {mark.rows.length} {mark.rows.length === 1 ? "row" : "rows"}
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}
