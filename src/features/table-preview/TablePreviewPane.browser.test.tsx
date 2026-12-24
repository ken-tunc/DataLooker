import { useState } from "react";
import { describe, expect, it, vi } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";
import type { TableEdits } from "../../bindings/TableEdits";
import { followPointer, type Ipc, renderApp, stubIpc } from "../../test/harness";
import type { TableTab } from "./hooks";
import { TablePreviewPane } from "./TablePreviewPane";

const tab: TableTab = {
  kind: "table",
  id: "tab-1",
  title: "shop.people",
  schema: "shop",
  table: "people",
  filter: "",
  sort: null,
  page: 0,
  asOf: null,
  shows: "rows",
  unsaved: false,
};

const shape = {
  types: { id: "bigint", name: "text", note: "text" },
  primary_key: ["id"],
};

const page = {
  result: {
    columns: [
      { name: "id", type_name: "INT8", instant: false },
      { name: "name", type_name: "TEXT", instant: false },
      { name: "note", type_name: "TEXT", instant: false },
    ],
    rows: [
      [1, "Ada", "first"],
      [2, "Grace", null],
    ],
    truncated: false,
    elapsed_ms: 3,
  },
  versions: ["900", "901"],
};

const definition = {
  definition: 'CREATE TABLE "shop"."people" (\n    "id" bigint NOT NULL\n);',
  indexes: [
    {
      name: "people_by_name",
      definition: "CREATE INDEX people_by_name ON shop.people USING btree (name)",
    },
  ],
  triggers: [],
};

async function preview(
  replies: Partial<Parameters<typeof stubIpc>[0]> = {},
  view: Partial<TableTab> = {},
) {
  const ipc = stubIpc({
    table_shape: shape,
    preview_table: page,
    commit_table_edits: 1,
    table_definition: definition,
    list_notes: [],
    ...replies,
  });
  const onView = vi.fn();
  const screen = await renderApp(
    <TablePreviewPane
      connectionId="c1"
      tab={{ ...tab, ...view }}
      hidden={false}
      onView={onView}
      onOpenRows={() => {}}
      onUnsaved={() => {}}
    />,
  );

  /** A cell is opened for editing by double-clicking it, as in the app. */
  const type = async (cell: string, column: string, value: string) => {
    await screen.getByText(cell, { exact: true }).dblClick();
    const input = screen.getByRole("textbox", { name: column });
    await input.fill(value);
    await userEvent.keyboard("{Enter}");
  };

  const saved = (): TableEdits | null => ipc.sent("commit_table_edits") ?? null;

  return { ipc, screen, type, saved, onView };
}

/** The connections and notes are read from the app's own store, not the server. */
function askedOfTheServer(ipc: Ipc): string[] {
  const local = ["list_connections", "list_notes"];
  return ipc.calls.map((call) => call.command).filter((command) => !local.includes(command));
}

describe("TablePreviewPane", () => {
  it("shows the rows the table holds", async () => {
    const { screen } = await preview();

    await expect.element(screen.getByText("Ada")).toBeVisible();
    await expect.element(screen.getByText("Grace")).toBeVisible();
    await expect.element(screen.getByText("2 rows on page 1")).toBeVisible();
  });

  it("asks the server for another order by the column's name, and says which it has", async () => {
    const { screen, onView } = await preview({}, { sort: { column: "name", descending: false } });
    const header = (name: RegExp) => screen.getByRole("columnheader", { name });

    await expect.element(header(/^name/)).toHaveAttribute("aria-sort", "ascending");
    await expect.element(header(/^id/)).not.toHaveAttribute("aria-sort");

    await header(/^name/).getByRole("button").click();
    expect(onView).toHaveBeenLastCalledWith({ sort: { column: "name", descending: true } });
    await header(/^id/).getByRole("button").click();
    expect(onView).toHaveBeenLastCalledWith({ sort: { column: "id", descending: false } });
  });

  it("turns the page with buttons that say what they do on hover", async () => {
    const { screen, onView } = await preview(
      { preview_table: { ...page, result: { ...page.result, truncated: true } } },
      { page: 1 },
    );
    const next = screen.getByRole("button", { name: "Next page" });
    const previous = screen.getByRole("button", { name: "Previous page" });

    await expect.element(next).toHaveAttribute("title", "Next page");
    await next.click();
    expect(onView).toHaveBeenLastCalledWith({ page: 2 });
    await previous.click();
    expect(onView).toHaveBeenLastCalledWith({ page: 0 });
  });

  it("says what a disabled button does on hover", async () => {
    const { screen } = await preview();
    const previous = screen.getByRole("button", { name: "Previous page" });
    await expect.element(previous).toBeDisabled();

    const box = previous.element().getBoundingClientRect();
    const under = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
    expect(under?.closest("button")?.title).toBe("Previous page");
  });

  it("reads the page once, with the versions an edit needs", async () => {
    const { ipc } = await preview();

    await expect
      .poll(() => ipc.calls.filter((call) => call.command === "preview_table"))
      .toHaveLength(1);
    expect(ipc.sent("preview_table")).toMatchObject({ versioned: true });
  });

  it("sends only the cell that changed, with the version it was read at", async () => {
    const { screen, type, saved } = await preview();

    await type("Ada", "name", "Katherine");

    await expect.element(screen.getByText("1 unsaved change")).toBeVisible();
    await screen.getByRole("button", { name: "Save" }).click();

    await expect.poll(saved).toEqual({
      connection_id: "c1",
      schema: "shop",
      table: "people",
      inserts: [],
      updates: [{ key: { id: "1" }, set: { name: "Katherine" }, version: "900" }],
      deletes: [],
    });
  });

  it("shows a point in time in the connection's zone, and edits it there", async () => {
    const { screen, saved } = await preview({
      list_connections: [
        {
          id: "c1",
          label: "Local",
          config: {
            kind: "postgres",
            host: "localhost",
            port: 5432,
            database: "shop",
            username: "admin",
          },
          command: null,
          command_while_selected: false,
          time_zone: "Asia/Tokyo",
          production: false,
          open_to_agents: false,
          agent_scan_limit: null,
          created_at: "2026-09-20T00:00:00Z",
        },
      ],
      table_shape: { types: { at: "timestamp with time zone" }, primary_key: ["at"] },
      preview_table: {
        result: {
          columns: [{ name: "at", type_name: "timestamp with time zone", instant: true }],
          rows: [["2025-01-02 10:00:00.0 +00:00:00"]],
          truncated: false,
          elapsed_ms: 1,
        },
        versions: ["900"],
      },
    });

    await screen.getByText("2025-01-02 19:00:00+09", { exact: true }).dblClick();
    await expect
      .element(screen.getByRole("textbox", { name: "at" }))
      .toHaveValue("2025-01-02 19:00:00+09");
    await userEvent.keyboard("{Enter}");
    await screen.getByRole("button", { name: "Save" }).click();

    // The key names the row as it was read; only what is shown is moved.
    await expect.poll(saved).toMatchObject({
      updates: [
        {
          key: { at: "2025-01-02 10:00:00.0 +00:00:00" },
          set: { at: "2025-01-02 19:00:00+09" },
        },
      ],
    });
  });

  it("adds a row with only the columns that were filled in", async () => {
    const { screen, saved } = await preview();

    await screen.getByRole("button", { name: "New row" }).click();
    await expect.element(screen.getByText("1 unsaved change")).toBeVisible();
    await screen.getByRole("button", { name: "Save" }).click();

    await expect.poll(saved).toMatchObject({ inserts: [{ values: {} }] });
  });

  it("shares a new row as unsaved, even by a cell nothing was typed in", async () => {
    const { ipc, screen } = await preview({ share_cells: null });

    await screen.getByRole("button", { name: "New row" }).click();
    await screen.getByRole("gridcell").first().click({ button: "right" });
    await screen.getByRole("menuitem", { name: "Share with agents" }).click();

    await expect.poll(() => ipc.sent("share_cells")).toMatchObject({ unsaved: true });
  });

  it("shares a new row as unsaved while its save is in flight", async () => {
    const { ipc, screen } = await preview({
      share_cells: null,
      commit_table_edits: () => new Promise<number>(() => {}),
    });

    await screen.getByRole("button", { name: "New row" }).click();
    await screen.getByRole("gridcell").nth(1).dblClick();
    await screen.getByRole("textbox", { name: "name" }).fill("Hopper");
    await userEvent.keyboard("{Enter}");
    await screen.getByRole("button", { name: "Save" }).click();
    await expect.poll(() => ipc.sent("commit_table_edits")).toBeDefined();
    await screen.getByText("Hopper").click({ button: "right" });
    await screen.getByRole("menuitem", { name: "Share with agents" }).click();

    await expect
      .poll(() => ipc.sent("share_cells"))
      .toMatchObject({ rows: [["Hopper"]], unsaved: true });
  });

  it("edits the stored row the reader chose while a new row sits above it", async () => {
    const { screen, type, saved } = await preview();

    await screen.getByRole("button", { name: "New row" }).click();
    await type("Grace", "name", "Hopper");
    await expect.element(screen.getByText("2 unsaved changes")).toBeVisible();
    await screen.getByRole("button", { name: "Save" }).click();

    await expect.poll(saved).toMatchObject({
      updates: [{ key: { id: "2" }, set: { name: "Hopper" }, version: "901" }],
    });
  });

  it("keeps a removed row on screen until it is saved", async () => {
    const { screen, saved } = await preview();

    await screen.getByText("Grace").click();
    await screen.getByRole("button", { name: "Remove row" }).click();

    await expect.element(screen.getByText("Grace")).toBeVisible();
    await screen.getByRole("button", { name: "Save" }).click();

    await expect.poll(saved).toMatchObject({
      deletes: [{ key: { id: "2" }, version: "901" }],
    });
  });

  it("discards everything at once", async () => {
    const { ipc, screen, type } = await preview();

    await type("Ada", "name", "Katherine");
    await screen.getByRole("button", { name: "Discard" }).click();

    await expect.element(screen.getByText("Ada")).toBeVisible();
    expect(ipc.sent("commit_table_edits")).toBeUndefined();
  });

  it("reads the page and the shape again when refreshed, keeping what was not saved", async () => {
    const { ipc, screen, type } = await preview();
    const reads = (command: string) => () => ipc.calls.filter((call) => call.command === command);

    await type("Ada", "name", "Katherine");
    await expect.poll(reads("preview_table")).toHaveLength(1);
    expect(reads("table_shape")()).toHaveLength(1);
    await screen.getByRole("button", { name: "Refresh" }).click();

    await expect.poll(reads("preview_table")).toHaveLength(2);
    expect(reads("table_shape")()).toHaveLength(2);
    await expect.element(screen.getByText("Katherine")).toBeVisible();
    await expect.element(screen.getByText("1 unsaved change")).toBeVisible();
  });

  it("tells the reader to reload when the row moved on", async () => {
    const { screen, type } = await preview({
      commit_table_edits: () => {
        throw { kind: "Conflict", message: "a row changed after it was read." };
      },
    });

    await type("Ada", "name", "Katherine");
    await screen.getByRole("button", { name: "Save" }).click();

    await expect
      .element(screen.getByText(/Reload the page to see what it holds now/))
      .toBeVisible();
  });

  it("points at the reader's open transaction when a save is refused for it", async () => {
    const { screen, type } = await preview({
      commit_table_edits: () => {
        throw { kind: "InTransaction", message: "a transaction is open in the editor." };
      },
    });

    await type("Ada", "name", "Katherine");
    await screen.getByRole("button", { name: "Save" }).click();

    await expect.element(screen.getByText(/Commit or roll it back in the header/)).toBeVisible();
    await expect
      .element(screen.getByText(/Reload the page to see what it holds now/))
      .not.toBeInTheDocument();
  });

  it("is read-only where a row cannot be named", async () => {
    const { screen } = await preview({ table_shape: { types: shape.types, primary_key: [] } });

    await expect
      .element(screen.getByText("Read-only: this relation has no primary key."))
      .toBeVisible();
    await expect.element(screen.getByRole("button", { name: "New row" })).not.toBeInTheDocument();
  });

  it("reads the rows of a table its driver cannot write, and says why rather than failing", async () => {
    const reason = "A BigQuery table cannot be edited.";
    const { screen } = await preview({
      table_shape: () => {
        throw { kind: "Unsupported", message: reason };
      },
      preview_table: { ...page, versions: [] },
    });

    await expect.element(screen.getByText("Ada")).toBeVisible();
    await expect.element(screen.getByText(reason)).toBeVisible();
    await expect.element(screen.getByRole("alert")).not.toBeInTheDocument();
  });

  it("colours the filter as SQL and applies it on submit", async () => {
    const { screen, onView } = await preview();

    await screen.getByRole("combobox", { name: "Filter" }).fill("note IS NULL");

    // The class Monaco gave each word, which names its colour.
    const colours = () =>
      new Map(
        [...document.querySelectorAll("[aria-hidden] span[class^=mtk]")].map((word) => [
          word.textContent?.trim(),
          word.className,
        ]),
      );
    // Monaco loads on first use.
    await expect.poll(() => colours().has("IS"), { timeout: 5000 }).toBe(true);
    expect(colours().get("IS")).not.toBe(colours().get("note"));

    await userEvent.keyboard("{Enter}");
    expect(onView).toHaveBeenCalledWith({ filter: "note IS NULL" });
  });

  it("offers the table's columns and keywords as the filter is typed", async () => {
    const { screen, onView } = await preview();
    await expect.element(screen.getByText("Ada")).toBeVisible();
    const filter = screen.getByRole("combobox", { name: "Filter" });

    await filter.click();
    await userEvent.keyboard("n");
    const options = screen.getByRole("listbox", { name: "Filter suggestions" }).getByRole("option");
    await expect
      .poll(() => options.elements().map((option) => option.textContent))
      .toEqual(["nameTEXT", "noteTEXT", "NOTkeyword", "NULLkeyword"]);

    // ⌃N moves down, as in any macOS text field; Enter takes the word rather
    // than applying the filter.
    await userEvent.keyboard("{Control>}n{/Control}{Enter}");
    await expect.element(filter).toHaveValue("note");
    expect(onView).not.toHaveBeenCalled();
    await expect.element(screen.getByRole("listbox")).not.toBeInTheDocument();

    await userEvent.keyboard(" is n");
    await screen.getByRole("option", { name: /^NULL/ }).click();
    await expect.element(filter).toHaveValue("note is NULL");

    await userEvent.keyboard("{Enter}");
    expect(onView).toHaveBeenCalledWith({ filter: "note is NULL" });
  });

  it("takes the first suggestion when the list opens under a resting pointer", async () => {
    const { screen } = await preview();
    await expect.element(screen.getByText("Ada")).toBeVisible();
    const filter = screen.getByRole("combobox", { name: "Filter" });
    const option = followPointer();

    await filter.click();
    await userEvent.keyboard("n");
    await userEvent.hover(screen.getByRole("option", { name: /^note/ }));
    await userEvent.keyboard("{Escape}");
    await expect.poll(option).toBeNull();
    await userEvent.keyboard("{Control>} {/Control}");
    await expect.poll(() => option()?.textContent).toContain("note");
    await userEvent.keyboard("{Enter}");

    await expect.element(filter).toHaveValue("name");
  });

  it("applies a word typed out in full on Enter, though longer ones start with it", async () => {
    const { screen, onView } = await preview();
    await expect.element(screen.getByText("Ada")).toBeVisible();

    await screen.getByRole("combobox", { name: "Filter" }).click();
    // `NOT` is a word of its own, and `note` starts with it.
    await userEvent.keyboard("id > 1 AND not");
    await expect.element(screen.getByRole("option", { name: /^note/ })).toBeVisible();
    await userEvent.keyboard("{Enter}");

    expect(onView).toHaveBeenCalledWith({ filter: "id > 1 AND not" });
  });

  it("closes a bracket as it is typed, and undoes it as one edit", async () => {
    const { screen, onView } = await preview();
    await expect.element(screen.getByText("Ada")).toBeVisible();
    const filter = screen.getByRole("combobox", { name: "Filter" });

    await filter.click();
    await userEvent.keyboard("id IN (");
    await expect.element(filter).toHaveValue("id IN ()");
    await userEvent.keyboard("{Backspace}");
    await expect.element(filter).toHaveValue("id IN ");
    await userEvent.keyboard("{ControlOrMeta>}z{/ControlOrMeta}");
    await expect.element(filter).toHaveValue("id IN ()");
    await userEvent.keyboard("{ControlOrMeta>}z{/ControlOrMeta}");
    await expect.element(filter).toHaveValue("id IN ");

    // A word is still completed in front of the closer, which is then typed over.
    await userEvent.keyboard("(na");
    await expect.element(screen.getByRole("option", { name: /^name/ })).toBeVisible();
    await userEvent.keyboard("{Enter}");
    await expect.element(filter).toHaveValue("id IN (name)");
    await userEvent.keyboard(") {Enter}");
    expect(onView).toHaveBeenCalledWith({ filter: "id IN (name) " });
  });

  it("submits on an Enter pressed before the closer typed over is released", async () => {
    const { screen, onView } = await preview();
    await expect.element(screen.getByText("Ada")).toBeVisible();
    const filter = screen.getByRole("combobox", { name: "Filter" });

    await filter.click();
    await userEvent.keyboard("(na");
    await expect.element(screen.getByRole("option", { name: /^name/ })).toBeVisible();
    await userEvent.keyboard("{)>}{Enter}{/)}");
    await expect.element(filter).toHaveValue("(na)");
    expect(onView).toHaveBeenCalledWith({ filter: "(na)" });
  });

  it("leaves a bracket the input method is taking to it", async () => {
    const { screen } = await preview();
    await expect.element(screen.getByText("Ada")).toBeVisible();
    const filter = screen.getByRole("combobox", { name: "Filter" });

    await filter.click();
    const key = new KeyboardEvent("keydown", {
      key: "(",
      keyCode: 229,
      bubbles: true,
      cancelable: true,
    });
    filter.element().dispatchEvent(key);
    expect(key.defaultPrevented).toBe(false);
    await expect.element(filter).toHaveValue("");
  });

  it("closes the suggestions when the caret moves away", async () => {
    const { screen } = await preview();
    await expect.element(screen.getByText("Ada")).toBeVisible();

    await screen.getByRole("combobox", { name: "Filter" }).click();
    await userEvent.keyboard("id > 1 AND n");
    await expect.element(screen.getByRole("listbox")).toBeVisible();
    await userEvent.keyboard("{Control>}a{/Control}");

    await expect.element(screen.getByRole("listbox")).not.toBeInTheDocument();
  });

  it("offers the columns of the table's shape when no page could be read", async () => {
    const { ipc, screen } = await preview({
      preview_table: () => {
        throw { kind: "Query", message: 'column "nme" does not exist' };
      },
    });
    await expect.poll(() => ipc.sent("preview_table")).toBeDefined();

    await screen.getByRole("combobox", { name: "Filter" }).click();
    await userEvent.keyboard("na");

    await expect.element(screen.getByRole("option", { name: /^name/ })).toBeVisible();
  });

  it("closes the suggestions on Escape and keeps what was typed", async () => {
    const { screen } = await preview();
    await expect.element(screen.getByText("Ada")).toBeVisible();
    const filter = screen.getByRole("combobox", { name: "Filter" });

    await filter.click();
    await userEvent.keyboard("na");
    await expect.element(screen.getByRole("option", { name: /^name/ })).toBeVisible();
    await userEvent.keyboard("{Escape}");

    await expect.element(screen.getByRole("listbox")).not.toBeInTheDocument();
    await expect.element(filter).toHaveValue("na");
  });
});

describe("TablePreviewPane showing the structure", () => {
  it("asks for the structure when the switch is used", async () => {
    const { screen, onView } = await preview();

    await screen.getByRole("button", { name: "Structure" }).click();

    expect(onView).toHaveBeenCalledWith({ shows: "structure" });
  });

  it("shows the statement that would make the table again", async () => {
    const { ipc, screen } = await preview({}, { shows: "structure" });

    // Once Monaco has coloured it, its spaces are non-breaking.
    await expect.element(screen.getByText(/CREATE\sTABLE\s"shop"\."people"/)).toBeVisible();
    await expect.element(screen.getByText(/CREATE\sINDEX\speople_by_name/)).toBeVisible();
    await expect.element(screen.getByText("No trigger.")).toBeVisible();
    expect(ipc.sent("table_definition")).toEqual({
      connection_id: "c1",
      schema: "shop",
      table: "people",
    });
  });

  it("asks the server for nothing but the structure", async () => {
    const { ipc, screen } = await preview({}, { shows: "structure" });

    await expect.element(screen.getByText(/CREATE\sTABLE/)).toBeVisible();
    // One connection serves a connection's queries in turn, so a page nobody
    // is looking at would hold up the definition that is on screen.
    expect(askedOfTheServer(ipc)).toEqual(["table_definition"]);
  });

  it("leaves the filter and the row buttons behind with the rows", async () => {
    const { screen } = await preview({}, { shows: "structure" });

    await expect.element(screen.getByText(/CREATE\sTABLE/)).toBeVisible();
    expect(screen.getByPlaceholder("WHERE …").elements()).toEqual([]);
    expect(screen.getByRole("button", { name: "New row" }).elements()).toEqual([]);
  });

  it("reads the structure again when refreshed, and nothing else", async () => {
    const { ipc, screen } = await preview({}, { shows: "structure" });

    await expect.element(screen.getByText(/CREATE\sTABLE/)).toBeVisible();
    await screen.getByRole("button", { name: "Refresh" }).click();

    await expect
      .poll(() => askedOfTheServer(ipc))
      .toEqual(["table_definition", "table_definition"]);
  });

  it("keeps a note half written through a look at the rows", async () => {
    const ipc = stubIpc({
      table_shape: shape,
      preview_table: page,
      table_definition: definition,
      list_notes: [],
      table_columns: [{ name: "name", data_type: "text", nullable: true, comment: null }],
    });
    function Pane() {
      const [view, setView] = useState<Partial<TableTab>>({ shows: "structure" });
      return (
        <TablePreviewPane
          connectionId="c1"
          tab={{ ...tab, ...view }}
          hidden={false}
          onView={(next) => setView((current) => ({ ...current, ...next }))}
          onOpenRows={() => {}}
          onUnsaved={() => {}}
        />
      );
    }
    const screen = await renderApp(<Pane />);
    await screen.getByRole("button", { name: "Add note" }).click();
    await screen.getByRole("combobox").selectOptions("name");
    await screen.getByRole("textbox", { name: "Note" }).fill("As they sign it");

    await screen.getByRole("button", { name: "Rows" }).click();
    await expect.element(screen.getByText("Ada", { exact: true })).toBeVisible();
    await expect.element(screen.getByRole("textbox", { name: "Note" })).not.toBeInTheDocument();
    await screen.getByRole("button", { name: "Structure" }).click();

    await expect
      .element(screen.getByRole("textbox", { name: "Note" }))
      .toHaveValue("As they sign it");
    await expect.element(screen.getByRole("combobox")).toHaveValue("name");
    expect(ipc.calls.filter(({ command }) => command === "table_columns")).toHaveLength(1);
  });

  it("shows what reading the structure complained about", async () => {
    const { screen } = await preview(
      {
        table_definition: () => {
          throw { kind: "NotFound", message: "shop.people" };
        },
      },
      { shows: "structure" },
    );

    await expect.element(screen.getByRole("alert")).toBeVisible();
  });
});

describe("TablePreviewPane on BigQuery", () => {
  const bigquery = {
    list_connections: [
      {
        id: "c1",
        label: "Warehouse",
        config: {
          kind: "bigquery",
          project_id: "shop",
          location: "US",
          credentials: { source: "adc" },
        } as const,
        command: null,
        command_while_selected: false,
        time_zone: "Asia/Tokyo",
        production: false,
        open_to_agents: false,
        agent_scan_limit: null,
        created_at: "2026-09-20T00:00:00Z",
      },
    ],
    table_shape: () => {
      throw { kind: "Unsupported", message: "A BigQuery table cannot be edited." };
    },
    preview_cost: { bytes: 1536 },
  };

  it("reads a point the reader wrote in the connection's zone, after saying what it costs", async () => {
    const { ipc, screen, onView } = await preview(bigquery);

    await screen.getByRole("button", { name: "Time travel" }).click();
    await screen.getByRole("textbox", { name: "Point in time" }).fill("2025-01-02 10:00:00");

    await expect
      .poll(() => ipc.sent("preview_cost"))
      .toMatchObject({
        as_of: "2025-01-02T01:00:00.000Z",
      });
    await expect
      .element(screen.getByText(/Reading a page scans 1\.5 KiB, about < \$0\.01\./))
      .toBeVisible();
    await screen.getByRole("button", { name: "Read" }).click();
    expect(onView).toHaveBeenCalledWith({ asOf: "2025-01-02T01:00:00.000Z" });
  });

  it("says the rows are from the past, and goes back to now", async () => {
    const { ipc, screen, onView } = await preview(bigquery, { asOf: "2025-01-02T01:00:00.000Z" });

    await expect
      .element(
        screen.getByText("Showing the table as it was at 2025-01-02 10:00:00+09 (Asia/Tokyo)."),
      )
      .toBeVisible();
    await expect
      .poll(() => ipc.sent("preview_table"))
      .toMatchObject({
        as_of: "2025-01-02T01:00:00.000Z",
      });
    await screen.getByRole("button", { name: "Back to now" }).click();
    expect(onView).toHaveBeenCalledWith({ asOf: null });
  });

  it("shares rows of the past with the time they are of", async () => {
    const asOf = "2025-01-02T01:00:00.000Z";
    const { ipc, screen } = await preview({ ...bigquery, share_cells: null }, { asOf });

    await screen.getByText("Ada").click({ button: "right" });
    await screen.getByRole("menuitem", { name: "Share with agents" }).click();

    await expect
      .poll(() => ipc.sent("share_cells"))
      .toMatchObject({ source: { kind: "table", as_of: asOf } });
  });

  it("shows why a relation cannot be read in the past before it is read", async () => {
    const { ipc, screen } = await preview({
      ...bigquery,
      preview_cost: () => {
        throw {
          kind: "Unsupported",
          message: "Only a table can be read as it was, and BigQuery calls this a VIEW.",
        };
      },
    });

    await screen.getByRole("button", { name: "Time travel" }).click();

    await expect
      .element(screen.getByRole("alert"))
      .toHaveTextContent("Only a table can be read as it was, and BigQuery calls this a VIEW.");
    // Nothing is read without the reader having seen what it would scan.
    await expect.element(screen.getByRole("button", { name: "Read" })).toBeDisabled();
    expect(ipc.sent("preview_table")).toMatchObject({ as_of: null });
  });

  it("offers no past for PostgreSQL, which keeps none", async () => {
    const { screen } = await preview();

    await expect.element(screen.getByText("Ada")).toBeVisible();
    expect(screen.getByRole("button", { name: "Time travel" }).query()).toBeNull();
  });
});
