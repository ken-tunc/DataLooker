import { type KeyboardEvent, useDeferredValue, useRef, useState } from "react";
import type { QueryResult } from "../../bindings/QueryResult";
import { useTimeZone } from "../connections/hooks";
import { type ColumnSort, holdsText, nextSort, sortedOrder } from "./arrange";
import { rowsInTimeZone } from "./cell";
import { ResultGrid } from "./ResultGrid";

/**
 * A statement's rows, sorted and searched where they are: all of them are
 * here, and running the statement again could change something, or on BigQuery
 * be billed again.
 */
export function StatementRows({
  result,
  connectionId,
}: {
  result: QueryResult;
  connectionId: string;
}) {
  const pane = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [sort, setSort] = useState<ColumnSort | null>(null);
  const [search, setSearch] = useState("");
  // The field keeps up with the typing while many rows are read behind it.
  const find = useDeferredValue(search).toLowerCase();
  const timeZone = useTimeZone(connectionId);

  // As the grid shows them, so that what is read there is what is found.
  const all = rowsInTimeZone(result, timeZone);
  const sorted = sort ? sortedOrder(result, sort).map((at) => all[at] ?? []) : all;
  const rows =
    find === "" ? sorted : sorted.filter((row) => row.some((cell) => holdsText(cell, find)));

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
          sort={sort}
          onSortColumn={(column) => setSort(nextSort(sort, column))}
          arrangement={{
            // A search reads the times as the zone writes them, so another zone
            // may find other rows.
            key: JSON.stringify([sort, find, find === "" ? null : timeZone]),
            all,
            rows,
            find,
          }}
        />
      </div>
    </div>
  );
}
