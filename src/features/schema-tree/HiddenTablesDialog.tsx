import { type FormEvent, useEffect, useId, useRef, useState } from "react";
import type { SchemaTree } from "../../bindings/SchemaTree";
import { describeError } from "../../lib/invoke";
import { hideTables } from "./hiddenTables";
import { useSetHiddenTables } from "./hooks";

const DAILY = "*_YYYYMMDD";

type Props = {
  connectionId: string;
  /** With every table, hidden or not, to count what the patterns would hide. */
  tree: SchemaTree;
  stored: string;
  onSaved: () => void;
  onClose: () => void;
};

export function HiddenTablesDialog({ connectionId, tree, stored, onSaved, onClose }: Props) {
  const save = useSetHiddenTables(connectionId);
  const dialog = useRef<HTMLDialogElement>(null);
  const fieldId = useId();
  const [patterns, setPatterns] = useState(stored);

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const total = tree.schemas.reduce((count, schema) => count + schema.tables.length, 0);
  const { hidden } = hideTables(tree, patterns);
  const daily = patterns.split("\n").some((line) => line.trim() === DAILY);

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    save.mutate(patterns.trim(), {
      onSuccess: () => {
        onSaved();
        dialog.current?.close();
      },
    });
  }

  return (
    <dialog
      ref={dialog}
      className="modal backdrop-blur-sm"
      onClose={onClose}
      // Closing mid-save would take the mutation's callbacks with it.
      onCancel={(event) => {
        if (save.isPending) event.preventDefault();
      }}
    >
      <div className="modal-box">
        <form onSubmit={handleSubmit}>
          <fieldset className="fieldset">
            <legend className="fieldset-legend text-lg">Hide tables by name</legend>

            <label className="label" htmlFor={`${fieldId}-patterns`}>
              Patterns, one a line
            </label>
            <textarea
              id={`${fieldId}-patterns`}
              className="textarea h-32 w-full font-mono text-sm"
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              value={patterns}
              aria-describedby={`${fieldId}-help`}
              onChange={(event) => setPatterns(event.target.value)}
            />
            <div className="flex items-center justify-between gap-2 text-sm">
              <span role="status">
                Hides {hidden} of {total} table{total === 1 ? "" : "s"}
              </span>
              <button
                type="button"
                className="btn btn-sm btn-ghost"
                disabled={daily}
                onClick={() => setPatterns([patterns.trimEnd(), DAILY].filter(Boolean).join("\n"))}
              >
                Add date suffix
              </button>
            </div>
            <div id={`${fieldId}-help`} className="text-muted flex flex-col gap-1 text-sm">
              <p>
                <code>*</code> is any text and <code>?</code> any one character. <code>YYYY</code>,{" "}
                <code>YYYYMM</code> and <code>YYYYMMDD</code> are a date, also written{" "}
                <code>YYYY_MM_DD</code>. Add the schema to match it too: <code>staging.*</code>
              </p>
              <p>Only this tree leaves them out. Table search and completion still find them.</p>
            </div>

            {save.isError && (
              <div role="alert" className="alert alert-soft alert-error mt-2 text-sm">
                <span>{describeError(save.error)}</span>
              </div>
            )}
          </fieldset>

          <div className="modal-action">
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={save.isPending}
              onClick={() => dialog.current?.close()}
            >
              Cancel
            </button>
            <button type="submit" className="btn btn-sm btn-primary" disabled={save.isPending}>
              {save.isPending && <span className="loading loading-spinner loading-xs" />}
              Save
            </button>
          </div>
        </form>
      </div>
      <form method="dialog" className="modal-backdrop">
        <button type="submit" disabled={save.isPending}>
          Close
        </button>
      </form>
    </dialog>
  );
}
