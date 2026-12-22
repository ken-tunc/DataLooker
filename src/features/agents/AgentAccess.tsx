import { Bot } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useToast } from "../../components/useToast";
import { describeError } from "../../lib/invoke";
import { useConnections } from "../connections/hooks";
import { useNotes, useNotesFollowAgents } from "../notes/hooks";
import { NotesDialog } from "../notes/NotesDialog";
import {
  useAgentAccess,
  useHiddenColumns,
  useSetAgentAccess,
  useSetHidden,
  useSharedCells,
  useStopSharing,
} from "./hooks";

/**
 * Shut until the reader opens it: anything on this machine could ask a port
 * about their databases.
 */
export function AgentAccess() {
  const [open, setOpen] = useState<"access" | "notes" | null>(null);
  const waiting = useNotes().data?.filter((note) => !note.approved).length ?? 0;
  // Here because this button is there for as long as the window is.
  useNotesFollowAgents();

  return (
    <>
      <button
        type="button"
        className="btn btn-ghost btn-square indicator"
        aria-label="Agents"
        aria-description={waiting > 0 ? suggestions(waiting) : undefined}
        title={waiting > 0 ? `Agents: ${suggestions(waiting)}` : "Agents"}
        onClick={() => setOpen("access")}
      >
        {waiting > 0 && (
          <span className="indicator-item badge badge-secondary badge-xs" aria-hidden>
            {waiting}
          </span>
        )}
        <Bot className="size-5" />
      </button>
      {open === "access" && (
        <AgentAccessDialog onShowNotes={() => setOpen("notes")} onClose={() => setOpen(null)} />
      )}
      {open === "notes" && <NotesDialog onClose={() => setOpen(null)} />}
    </>
  );
}

function suggestions(waiting: number): string {
  return waiting === 1 ? "1 suggested note" : `${waiting} suggested notes`;
}

function AgentAccessDialog({
  onShowNotes,
  onClose,
}: {
  onShowNotes: () => void;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const { show } = useToast();
  const access = useAgentAccess();
  const set = useSetAgentAccess();

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const enabled = access.data?.enabled ?? false;
  const url = access.data ? `http://127.0.0.1:${access.data.port}/mcp` : "";

  function copy(what: string, value: string) {
    void navigator.clipboard
      .writeText(value)
      .then(() => show(`${what} copied`, "success"))
      .catch((error: unknown) => show(describeError(error), "error"));
  }

  return (
    <dialog
      ref={dialog}
      className="modal backdrop-blur-sm"
      aria-labelledby="agents-title"
      onClose={onClose}
    >
      <div className="modal-box">
        <h3 id="agents-title" className="text-lg font-semibold">
          Agents
        </h3>
        <p className="text-muted py-2 text-sm">
          An agent that can reach this app can list the connections open to agents and read what
          they hold. It answers on this machine only, and only whoever presents the token.
        </p>
        <OpenConnections />

        <label className="flex cursor-pointer items-center gap-2 py-2">
          <input
            type="checkbox"
            className="toggle toggle-sm"
            checked={enabled}
            disabled={access.isPending || set.isPending}
            onChange={(event) =>
              set.mutate(event.target.checked, {
                onError: (error) => show(describeError(error), "error"),
              })
            }
          />
          Answer agents
          {set.isPending && <span className="loading loading-spinner loading-xs" />}
        </label>

        {enabled && access.data && (
          <div className="flex flex-col gap-2 pt-2">
            <Handed what="Address" value={url} onCopy={copy} />
            <Handed what="Token" value={access.data.token} onCopy={copy} secret />
          </div>
        )}

        <SharedNow />
        <Notes onShow={onShowNotes} />

        <div className="modal-action">
          <button type="button" className="btn btn-sm btn-ghost" onClick={onClose}>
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

/** What answering agents would give away, named before the reader turns it on. */
function OpenConnections() {
  const connections = useConnections();
  if (!connections.data) return null;
  const open = connections.data.filter((connection) => connection.open_to_agents);

  return (
    <>
      <p className="py-2 text-sm">
        {open.length === 0
          ? "No connection is open to agents."
          : `Open to agents: ${open.map((connection) => connection.label).join(", ")}.`}{" "}
        <span className="text-muted">Edit a connection to change this.</span>
      </p>
      {open.map(({ id, label }) => (
        <HiddenColumns key={id} connectionId={id} label={label} />
      ))}
    </>
  );
}

/**
 * Here as well as in the schema tree, since a column that was dropped or
 * renamed has no row there and stops every agent's query until it is let go.
 */
function HiddenColumns({ connectionId, label }: { connectionId: string; label: string }) {
  const hidden = useHiddenColumns(connectionId);
  const set = useSetHidden(connectionId);
  const { show } = useToast();
  if (hidden.isError) {
    return <p className="text-error py-1 text-sm">{describeError(hidden.error)}</p>;
  }
  if (!hidden.data || hidden.data.length === 0) return null;

  return (
    <div className="py-1 text-sm">
      <h4 id={`hidden-${connectionId}`}>Hidden from agents in {label}</h4>
      <ul aria-labelledby={`hidden-${connectionId}`} className="max-h-40 overflow-y-auto">
        {hidden.data.map((column) => {
          const name = `${column.schema}.${column.table}.${column.column}`;
          return (
            <li key={JSON.stringify(column)} className="flex items-center gap-2">
              <span className="grow truncate" title={name}>
                {name}
              </span>
              <button
                type="button"
                className="btn btn-ghost btn-xs shrink-0"
                aria-label={`Show ${name} to agents`}
                disabled={set.isPending}
                onClick={() =>
                  set.mutate(
                    { column, hidden: false },
                    { onError: (error) => show(describeError(error), "error") },
                  )
                }
              >
                Show
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** What of the reader's screen agents can read, and the way to take it back. */
function SharedNow() {
  const shared = useSharedCells();
  const connections = useConnections();
  const stop = useStopSharing();
  const { show } = useToast();
  if (!shared.data) return null;
  const { connection_id, rows, columns } = shared.data;
  const label = connections.data?.find(({ id }) => id === connection_id)?.label;
  const names = columns.join(", ");

  return (
    <div className="flex items-center gap-2 pt-4 text-sm">
      <span className="line-clamp-2 grow" title={names}>
        Shared with agents: {rows} {rows === 1 ? "row" : "rows"}
        {label !== undefined && ` from ${label}`} ({names})
      </span>
      <button
        type="button"
        className="btn btn-sm shrink-0"
        disabled={stop.isPending}
        onClick={() =>
          stop.mutate(undefined, { onError: (error) => show(describeError(error), "error") })
        }
      >
        Stop sharing
      </button>
    </div>
  );
}

/** What agents are told beyond the schema, and what they would add to it. */
function Notes({ onShow }: { onShow: () => void }) {
  const notes = useNotes();
  const waiting = notes.data?.filter((note) => !note.approved).length ?? 0;

  return (
    <div className="flex items-center gap-2 pt-4 text-sm">
      <span className="grow">
        {waiting === 0
          ? "Notes on tables, for what a schema does not say."
          : `${suggestions(waiting)} to keep or dismiss.`}
      </span>
      <button type="button" className="btn btn-sm shrink-0" onClick={onShow}>
        Notes
      </button>
    </div>
  );
}

/** One thing to hand an agent, shown so it can be read and copied. */
function Handed({
  what,
  value,
  secret = false,
  onCopy,
}: {
  what: string;
  value: string;
  secret?: boolean;
  onCopy: (what: string, value: string) => void;
}) {
  return (
    <div className="flex items-center gap-2">
      <span className="w-20 shrink-0 text-sm">{what}</span>
      <input
        className="input input-sm grow font-mono text-xs"
        readOnly
        // Not hidden: it is worth something only on this machine, and the
        // reader has to read it to hand it on.
        value={value}
        aria-label={what}
      />
      <button
        type="button"
        className="btn btn-sm"
        onClick={() => onCopy(what, value)}
        aria-label={`Copy ${secret ? "the token" : what.toLowerCase()}`}
      >
        Copy
      </button>
    </div>
  );
}
