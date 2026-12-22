import { useEffect, useId, useRef } from "react";
import { SqlText } from "../../components/SqlText";
import { useProduction } from "../connections/hooks";

type Props = {
  connectionId: string;
  sql: string;
  onTry: () => void;
  onClose: () => void;
};

/**
 * Asked every time, not only of what looks risky: a trial is a real run, and
 * what it does to others while it lasts is not in the statement to read.
 */
export function TrialDialog({ connectionId, sql, onTry, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const first = useRef<HTMLButtonElement>(null);
  const heading = useId();
  const production = useProduction(connectionId);

  useEffect(() => {
    dialog.current?.showModal();
    // `autoFocus` runs while the dialog is still closed, and `showModal` then
    // focuses whichever button comes first.
    first.current?.focus();
  }, []);

  return (
    <dialog
      ref={dialog}
      className="modal backdrop-blur-sm"
      aria-labelledby={heading}
      onClose={onClose}
    >
      <div className="modal-box flex max-w-2xl flex-col gap-3">
        <h3 id={heading} className="text-lg font-semibold">
          Try this statement?
        </h3>
        {production && (
          <div role="alert" className="alert alert-soft alert-warning text-sm">
            This connection is marked production.
          </div>
        )}
        <p className="text-sm">
          It runs, shows each row it changes before and after, and is rolled back.
        </p>
        <ul className="text-muted flex list-disc flex-col gap-1 pl-5 text-sm">
          <li>
            Until then it locks the rows it changes, and anyone else writing to them waits. It is
            stopped if that takes more than a few seconds.
          </li>
          <li>
            A rollback does not give back the numbers it took from a sequence, or undo what a
            trigger does outside the database.
          </li>
          <li>What a trigger writes to other tables is counted, except a TRUNCATE.</li>
        </ul>
        <SqlText className="max-h-48">{sql}</SqlText>
        <div className="modal-action mt-0">
          {/* On production a second Enter must not be what starts it. */}
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            ref={production ? first : null}
            onClick={() => dialog.current?.close()}
          >
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            ref={production ? null : first}
            onClick={() => {
              onTry();
              dialog.current?.close();
            }}
          >
            Try and roll back
          </button>
        </div>
      </div>
      <form method="dialog" className="modal-backdrop">
        <button type="submit">Close</button>
      </form>
    </dialog>
  );
}
