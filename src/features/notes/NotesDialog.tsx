import { useEffect, useId, useRef } from "react";
import type { TableNote } from "../../bindings/TableNote";
import { describeError } from "../../lib/invoke";
import { useConnections } from "../connections/hooks";
import { useNotes } from "./hooks";
import { NoteRow } from "./NoteRow";

/**
 * Every note, whichever connection it is on: suggestions come for connections
 * that are not in front, and a table that was renamed leaves notes that no
 * table's own list shows.
 */
export function NotesDialog({ onClose }: { onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useId();
  const notes = useNotes();
  const suggested = notes.data?.filter((note) => !note.approved) ?? [];
  const kept = notes.data?.filter((note) => note.approved) ?? [];

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  return (
    <dialog
      ref={dialog}
      className="modal backdrop-blur-sm"
      aria-labelledby={heading}
      onClose={onClose}
    >
      <div className="modal-box flex max-h-[80vh] w-11/12 max-w-2xl flex-col">
        <h3 id={heading} className="text-lg font-semibold">
          Notes
        </h3>
        <p className="text-muted py-2 text-sm">
          What the schema does not say. Agents are given the notes you keep on the connections open
          to them. Add your own in a table&apos;s structure.
        </p>
        <div className="flex min-h-0 flex-col gap-4 overflow-y-auto">
          {notes.isPending ? (
            <p className="text-faint text-sm">Reading the notes…</p>
          ) : notes.isError ? (
            <div role="alert" className="alert alert-soft alert-error text-sm">
              <span>{describeError(notes.error)}</span>
            </div>
          ) : notes.data.length === 0 ? (
            <p className="text-faint text-sm">No notes yet.</p>
          ) : (
            <>
              <Group title="Suggested by agents" notes={suggested} />
              <Group title="Kept" notes={kept} />
            </>
          )}
        </div>
        <div className="modal-action">
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            onClick={() => dialog.current?.close()}
          >
            Close
          </button>
        </div>
      </div>
      <form method="dialog" className="modal-backdrop">
        <button type="submit">Close</button>
      </form>
    </dialog>
  );
}

function Group({ title, notes }: { title: string; notes: TableNote[] }) {
  const heading = useId();
  const connections = useConnections();
  if (notes.length === 0) return null;

  function about({ connection_id, schema, table, column }: TableNote): string {
    const label = connections.data?.find(({ id }) => id === connection_id)?.label;
    const place = [schema, table, ...(column === null ? [] : [column])].join(".");
    return label === undefined ? place : `${label} · ${place}`;
  }

  return (
    <section aria-labelledby={heading}>
      <h4 id={heading} className="section-title">
        {title}
      </h4>
      <ul className="list">
        {notes.map((note) => (
          <NoteRow key={note.id} note={note} about={about(note)} />
        ))}
      </ul>
    </section>
  );
}
