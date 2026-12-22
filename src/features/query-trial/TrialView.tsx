import { useState } from "react";
import type { QueryColumn } from "../../bindings/QueryColumn";
import type { Trial } from "../../bindings/Trial";
import type { TriedRow } from "../../bindings/TriedRow";
import { useTimeZone } from "../connections/hooks";
import { formatCell, inTimeZone } from "../query/cell";
import { columnsShown, countedRows, wouldAlso, wouldDo } from "./trial";

/** What a statement would change, each row's old values above its new ones. */
export function TrialView({ trial, connectionId }: { trial: Trial; connectionId: string }) {
  const [all, setAll] = useState(false);
  const timeZone = useTimeZone(connectionId);
  const narrowed = columnsShown(trial);
  const shown = all ? trial.columns.map((_, at) => at) : narrowed;
  const total = trial.inserted + trial.updated + trial.deleted;

  return (
    <div className="flex h-full min-h-0 flex-col gap-2">
      <div className="flex shrink-0 items-start gap-3 text-sm">
        <div className="grow">
          <p>
            {wouldDo(trial)} <span className="text-muted">Rolled back, so nothing was kept.</span>
          </p>
          {trial.also.length > 0 && (
            <p className="text-warning">
              {wouldAlso(trial.also)}{" "}
              <span className="text-muted">
                That is by a trigger, a foreign key, or a WITH in the statement.
              </span>
            </p>
          )}
          {trial.rows.length < total && (
            <p className="text-muted">Showing the first {countedRows(trial.rows.length)}.</p>
          )}
        </div>
        {narrowed.length < trial.columns.length && (
          <label className="flex shrink-0 cursor-pointer items-center gap-2">
            <input
              type="checkbox"
              className="checkbox checkbox-sm"
              checked={all}
              onChange={(event) => setAll(event.target.checked)}
            />
            All columns
          </label>
        )}
      </div>
      {trial.rows.length > 0 && (
        <div className="hairline min-h-0 flex-1 overflow-auto rounded-box border">
          <table aria-label="Rows it would change" className="table-sm table-pin-rows table">
            <thead>
              <tr>
                <th className="w-0">
                  <span className="sr-only">Side</span>
                </th>
                {shown.map((at) => (
                  <th key={at} className="font-mono whitespace-nowrap">
                    {trial.columns[at]?.name}
                  </th>
                ))}
              </tr>
            </thead>
            {trial.rows.map((row, index) => (
              <Change
                key={index}
                row={row}
                columns={trial.columns}
                shown={shown}
                timeZone={timeZone}
              />
            ))}
          </table>
        </div>
      )}
    </div>
  );
}

const SIDES = {
  before: { sign: "−", name: "Before", tint: "bg-error/20" },
  after: { sign: "+", name: "After", tint: "bg-success/20" },
} as const;

function Change({
  row,
  columns,
  shown,
  timeZone,
}: {
  row: TriedRow;
  columns: QueryColumn[];
  shown: number[];
  timeZone: string;
}) {
  // A row added or deleted differs in every cell.
  const whole = !row.before || !row.after;
  return (
    // The line goes between changes rather than between a change's two sides.
    <tbody className="hairline border-b last:border-b-0">
      {(["before", "after"] as const).map((side) => {
        const cells = row[side];
        if (!cells) return null;
        const { sign, name, tint } = SIDES[side];
        return (
          <tr key={side} className="border-none">
            <th scope="row" className="text-muted font-mono">
              <span aria-hidden="true">{sign}</span>
              <span className="sr-only">{name}</span>
            </th>
            {shown.map((at) => {
              const cell = cells[at];
              const text = formatCell(columns[at]?.instant ? inTimeZone(cell, timeZone) : cell);
              return (
                <td
                  key={at}
                  title={text}
                  className={`max-w-80 truncate font-mono ${
                    whole || row.changed.includes(at) ? tint : "text-muted"
                  } ${cell === null ? "italic" : ""}`}
                >
                  {text}
                </td>
              );
            })}
          </tr>
        );
      })}
    </tbody>
  );
}
