import { Plus } from "lucide-react";
import { type FormEvent, useState } from "react";
import { IconButton } from "../../components/IconButton";
import { useToast } from "../../components/useToast";
import { describeError } from "../../lib/invoke";
import { useColumnsOf } from "../schema-tree/hooks";
import { useAddNote, useNotes } from "./hooks";
import { NoteRow } from "./NoteRow";

type Props = {
  connectionId: string;
  schema: string;
  table: string;
  /** Off screen, the columns are not read again. */
  hidden: boolean;
};

/** What the reader, or an agent they agreed with, knows about one table. */
export function TableNotes({ connectionId, schema, table, hidden }: Props) {
  const notes = useNotes();
  const [adding, setAdding] = useState(false);
  const own = notes.data?.filter(
    (note) => note.connection_id === connectionId && note.schema === schema && note.table === table,
  );

  return (
    <section className="flex flex-col gap-2" aria-label="Notes">
      <div className="flex items-center gap-2">
        <h2 className="section-title">Notes</h2>
        <span className="text-faint grow text-xs">
          Kept in DataLooker and given to agents, never written to the database.
        </span>
        {!adding && <IconButton icon={Plus} label="Add note" onClick={() => setAdding(true)} />}
      </div>
      {adding && (
        <NewNote
          connectionId={connectionId}
          schema={schema}
          table={table}
          hidden={hidden}
          onClose={() => setAdding(false)}
        />
      )}
      {notes.isError ? (
        <div role="alert" className="alert alert-soft alert-error text-sm">
          <span>{describeError(notes.error)}</span>
        </div>
      ) : own?.length ? (
        <ul className="list">
          {own.map((note) => (
            <NoteRow key={note.id} note={note} about={note.column ?? "Whole table"} />
          ))}
        </ul>
      ) : (
        own && !adding && <p className="text-faint text-sm">No note yet.</p>
      )}
    </section>
  );
}

/** Mounted only while adding, so the columns are not read until they are needed. */
function NewNote({
  connectionId,
  schema,
  table,
  hidden,
  onClose,
}: Props & { onClose: () => void }) {
  const { show } = useToast();
  const add = useAddNote();
  const [column, setColumn] = useState("");
  const [text, setText] = useState("");
  const [read] = useColumnsOf(connectionId, hidden ? [] : [{ schema, table }]).values();
  const columns = read?.status === "read" ? read.columns : [];

  function submit(event: FormEvent) {
    event.preventDefault();
    add.mutate(
      { connection_id: connectionId, schema, table, column: column || null, note: text },
      { onSuccess: onClose, onError: (error) => show(describeError(error), "error") },
    );
  }

  return (
    <form className="flex flex-col gap-2" onSubmit={submit}>
      <select
        className="select select-sm"
        aria-label="What the note is about"
        value={column}
        onChange={(event) => setColumn(event.target.value)}
      >
        <option value="">Whole table</option>
        {columns.map(({ name }) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </select>
      {read?.status === "failed" && (
        <p className="text-error text-sm">The columns could not be read: {read.message}</p>
      )}
      <textarea
        className="textarea textarea-sm w-full text-sm"
        aria-label="Note"
        placeholder="9 means the customer left"
        value={text}
        onChange={(event) => setText(event.target.value)}
      />
      <div className="flex gap-2">
        <button
          type="submit"
          className="btn btn-sm btn-primary"
          disabled={add.isPending || text.trim() === ""}
        >
          Add
        </button>
        <button
          type="button"
          className="btn btn-sm btn-ghost"
          disabled={add.isPending}
          onClick={onClose}
        >
          Cancel
        </button>
      </div>
    </form>
  );
}
