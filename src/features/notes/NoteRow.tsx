import { Pencil, Trash2 } from "lucide-react";
import { type FormEvent, useState } from "react";
import type { TableNote } from "../../bindings/TableNote";
import { IconButton } from "../../components/IconButton";
import { describeError } from "../../lib/invoke";
import { useDeleteNote, useKeepNote } from "./hooks";

type Doing = { kind: "reading" } | { kind: "editing"; text: string } | { kind: "deleting" };

/**
 * One note and what the reader can do with it. A suggestion is dismissed
 * without asking again: it was never theirs.
 */
export function NoteRow({ note, about }: { note: TableNote; about: string }) {
  const keep = useKeepNote();
  const remove = useDeleteNote();
  const [doing, setDoing] = useState<Doing>({ kind: "reading" });
  const busy = keep.isPending || remove.isPending;
  // Said here rather than in a toast, which a dialog's backdrop covers.
  const failure = keep.error ?? remove.error;

  function turnTo(next: Doing) {
    keep.reset();
    remove.reset();
    setDoing(next);
  }

  function save(text: string) {
    remove.reset();
    keep.mutate({ id: note.id, note: text }, { onSuccess: () => setDoing({ kind: "reading" }) });
  }

  function discard() {
    keep.reset();
    remove.mutate(note.id);
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if (doing.kind === "editing") save(doing.text);
  }

  return (
    <li className="list-row items-start px-0 py-2" aria-label={`${about}: ${note.note}`}>
      <div className="list-col-grow flex min-w-0 flex-col gap-1">
        <div className="flex items-center gap-2">
          <span className="text-muted min-w-0 font-mono text-xs wrap-anywhere">{about}</span>
          {!note.approved && (
            <span className="badge badge-soft badge-secondary badge-xs shrink-0">suggested</span>
          )}
        </div>
        {doing.kind === "editing" ? (
          <form className="flex flex-col gap-2" onSubmit={submit}>
            <textarea
              className="textarea textarea-sm w-full text-sm"
              aria-label={`Note on ${about}`}
              value={doing.text}
              onChange={(event) => setDoing({ kind: "editing", text: event.target.value })}
            />
            <div className="flex gap-1">
              <button type="submit" className="btn btn-primary btn-xs" disabled={busy}>
                {note.approved ? "Save" : "Keep"}
              </button>
              <button
                type="button"
                className="btn btn-ghost btn-xs"
                disabled={busy}
                onClick={() => turnTo({ kind: "reading" })}
              >
                Cancel
              </button>
            </div>
          </form>
        ) : (
          <p className="text-sm wrap-anywhere whitespace-pre-wrap">{note.note}</p>
        )}
        {!note.approved && note.reason !== null && (
          <p className="text-muted text-sm wrap-anywhere whitespace-pre-wrap">Why: {note.reason}</p>
        )}
        {failure && (
          <div role="alert" className="alert alert-soft alert-error text-sm">
            <span>{describeError(failure)}</span>
          </div>
        )}
      </div>
      {doing.kind === "reading" && (
        <div className="flex gap-1">
          {!note.approved && (
            <button
              type="button"
              className="btn btn-xs"
              disabled={busy}
              onClick={() => save(note.note)}
            >
              Keep
            </button>
          )}
          <IconButton
            icon={Pencil}
            label="Edit"
            size="xs"
            className="btn-ghost"
            disabled={busy}
            onClick={() => turnTo({ kind: "editing", text: note.note })}
          />
          {note.approved ? (
            <IconButton
              icon={Trash2}
              label="Delete"
              size="xs"
              className="btn-ghost text-error"
              disabled={busy}
              onClick={() => turnTo({ kind: "deleting" })}
            />
          ) : (
            <button
              type="button"
              className="btn btn-ghost btn-xs text-error"
              disabled={busy}
              onClick={discard}
            >
              Dismiss
            </button>
          )}
        </div>
      )}
      {doing.kind === "deleting" && (
        <div className="flex items-center gap-1">
          <span className="text-sm">Delete this note?</span>
          <button type="button" className="btn btn-error btn-xs" disabled={busy} onClick={discard}>
            Delete
          </button>
          <button
            type="button"
            className="btn btn-ghost btn-xs"
            disabled={busy}
            onClick={() => turnTo({ kind: "reading" })}
          >
            Cancel
          </button>
        </div>
      )}
    </li>
  );
}
