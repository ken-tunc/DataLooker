import { describe, expect, it } from "vite-plus/test";
import type { TableNote } from "../../bindings/TableNote";
import { renderApp, type Replies, stubIpc } from "../../test/harness";
import { AgentAccess } from "../agents/AgentAccess";
import { TableNotes } from "./TableNotes";

const suggested: TableNote = {
  id: "n1",
  connection_id: "c1",
  schema: "shop",
  table: "people",
  column: "status",
  note: "9 means gone",
  reason: "Every row with it has left_at",
  approved: false,
};
const kept: TableNote = {
  ...suggested,
  id: "n2",
  column: null,
  note: "One row per household",
  reason: null,
  approved: true,
};

/** Stands in for the backend's list, which the other commands change. */
function backend(notes: TableNote[]): Replies {
  let held = notes;
  return {
    list_connections: [],
    agent_access: { enabled: false, token: "", port: 0 },
    shared_cells: null,
    table_columns: [{ name: "status", data_type: "integer", nullable: true, comment: null }],
    list_notes: () => held,
    add_note: (input) => {
      held = [...held, { ...input, id: "new", reason: null, approved: true }];
      return "new";
    },
    keep_note: ({ note_id, note }) => {
      held = held.map((one) => (one.id === note_id ? { ...one, note, approved: true } : one));
      return null;
    },
    delete_note: ({ note_id }) => {
      held = held.filter(({ id }) => id !== note_id);
      return null;
    },
  };
}

describe("the notes agents suggest", () => {
  async function review(replies: Replies) {
    const ipc = stubIpc(replies);
    const screen = await renderApp(<AgentAccess />);
    await screen.getByRole("button", { name: "Agents" }).click();
    await screen.getByRole("button", { name: "Notes" }).click();
    return { ipc, screen };
  }

  it("are counted on the button as soon as an agent suggests one", async () => {
    let held: TableNote[] = [kept];
    const ipc = stubIpc({ ...backend([]), list_notes: () => held });
    const screen = await renderApp(<AgentAccess />);
    const button = screen.getByRole("button", { name: "Agents" });
    await expect.poll(() => ipc.calls.map(({ command }) => command)).toContain("list_notes");
    await expect.element(button).toHaveAttribute("title", "Agents");

    held = [kept, suggested];
    ipc.emit("agent:note", suggested);

    await expect.element(button).toHaveAttribute("title", "Agents: 1 suggested note");
  });

  it("are kept as they were shown", async () => {
    const { ipc, screen } = await review(backend([kept, suggested]));
    await expect.element(screen.getByText("Why: Every row with it has left_at")).toBeVisible();

    await screen.getByRole("button", { name: "Keep" }).click();

    await expect.poll(() => ipc.sent("keep_note")).toEqual({ note_id: "n1", note: "9 means gone" });
    await expect.element(screen.getByText("Suggested by agents")).not.toBeInTheDocument();
    await expect.element(screen.getByText("9 means gone")).toBeVisible();
  });

  it("are kept in the reader's words when they are edited first", async () => {
    const { ipc, screen } = await review(backend([suggested]));

    await screen.getByRole("button", { name: "Edit" }).click();
    await screen.getByRole("textbox").fill("9 means the customer left");
    await screen.getByRole("button", { name: "Keep" }).click();

    await expect
      .poll(() => ipc.sent("keep_note"))
      .toEqual({ note_id: "n1", note: "9 means the customer left" });
    await expect.element(screen.getByText("9 means the customer left")).toBeVisible();
  });

  it("are dismissed at once, while a kept one asks first", async () => {
    const { ipc, screen } = await review(backend([kept, suggested]));

    await screen.getByRole("button", { name: "Dismiss" }).click();
    await expect.element(screen.getByText("9 means gone")).not.toBeInTheDocument();
    expect(ipc.sent("delete_note")).toEqual({ note_id: "n1" });

    await screen.getByRole("button", { name: "Delete" }).click();
    await expect.element(screen.getByText("Delete this note?")).toBeVisible();
    expect(ipc.sent("delete_note")).toEqual({ note_id: "n1" });
    await screen.getByRole("button", { name: "Delete" }).click();
    await expect.element(screen.getByText("No notes yet.")).toBeVisible();
  });

  it("name the whole place they are about, however long", async () => {
    const { screen } = await review(
      backend([
        {
          ...suggested,
          schema: "analytics_123456789",
          table: "customer_lifetime_value_monthly",
          column: "acquisition_channel_status",
        },
      ]),
    );
    const place = screen.getByText(
      "analytics_123456789.customer_lifetime_value_monthly.acquisition_channel_status",
      { exact: true },
    );
    await expect.element(place).toBeVisible();

    const { scrollWidth, clientWidth } = place.element();
    expect(scrollWidth).toBeLessThanOrEqual(clientWidth);
  });

  it("say in the dialog why one could not be kept", async () => {
    const { screen } = await review({
      ...backend([suggested]),
      keep_note: () => {
        throw { kind: "Conflict", message: "this is already noted there" };
      },
    });
    const dialog = screen.getByRole("dialog", { name: "Notes" });

    await dialog.getByRole("button", { name: "Keep" }).click();
    await expect
      .element(dialog.getByRole("alert"))
      .toHaveTextContent("this is already noted there");

    await dialog.getByRole("button", { name: "Edit" }).click();
    await expect.element(dialog.getByRole("alert")).not.toBeInTheDocument();
  });
});

describe("TableNotes", () => {
  it("shows the table's own notes and adds one to a column", async () => {
    const ipc = stubIpc(
      backend([kept, { ...kept, id: "n3", table: "orders", note: "Another table's" }]),
    );
    const screen = await renderApp(
      <TableNotes connectionId="c1" schema="shop" table="people" hidden={false} />,
    );
    await expect.element(screen.getByText("One row per household")).toBeVisible();
    expect(screen.getByText("Another table's").elements()).toEqual([]);

    await screen.getByRole("button", { name: "Add note" }).click();
    await screen.getByRole("combobox").selectOptions("status");
    await screen.getByRole("textbox", { name: "Note" }).fill("9 means gone");
    await screen.getByRole("button", { name: "Add", exact: true }).click();

    await expect
      .poll(() => ipc.sent("add_note"))
      .toEqual({
        connection_id: "c1",
        schema: "shop",
        table: "people",
        column: "status",
        note: "9 means gone",
      });
    await expect
      .element(screen.getByRole("listitem", { name: "status: 9 means gone" }))
      .toBeVisible();
  });

  it("keeps what was written when it could not be added", async () => {
    stubIpc({
      ...backend([]),
      add_note: () => {
        throw { kind: "Conflict", message: "this is already noted there" };
      },
    });
    const screen = await renderApp(
      <TableNotes connectionId="c1" schema="shop" table="people" hidden={false} />,
    );

    await screen.getByRole("button", { name: "Add note" }).click();
    await screen.getByRole("textbox", { name: "Note" }).fill("Before tax");
    await screen.getByRole("button", { name: "Add", exact: true }).click();

    await expect.element(screen.getByText("this is already noted there")).toBeVisible();
    await expect.element(screen.getByRole("textbox", { name: "Note" })).toHaveValue("Before tax");
  });
});
