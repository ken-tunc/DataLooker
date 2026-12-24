import { describe, expect, it, vi } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";
import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import type { SchemaTree } from "../../bindings/SchemaTree";
import { renderApp, splitAtSemicolons, stubIpc } from "../../test/harness";
import { AppShell } from "./AppShell";

const local: ConnectionRecord = {
  id: "id-1",
  label: "Local",
  config: {
    kind: "postgres",
    host: "localhost",
    port: 5432,
    database: "datalooker",
    username: "admin",
  },
  command: null,
  command_while_selected: false,
  time_zone: null,
  production: false,
  open_to_agents: false,
  agent_scan_limit: null,
  created_at: "2026-09-20T00:00:00Z",
};

const staging: ConnectionRecord = { ...local, id: "id-2", label: "Staging" };

const tree: SchemaTree = {
  schemas: [
    {
      name: "shop",
      sequences: [],
      types: [],
      routines: [],
      tables: [{ name: "people", kind: "table", comment: null }],
    },
  ],
};

const definition = {
  definition: 'CREATE TABLE "shop"."people" ("id" bigint NOT NULL);',
  indexes: [],
  triggers: [],
};

const page = {
  result: {
    columns: [{ name: "id", type_name: "INT8", instant: false }],
    rows: [[4242]],
    truncated: false,
    elapsed_ms: 2,
  },
  versions: ["900"],
};

async function shell(replies: Parameters<typeof stubIpc>[0] = {}) {
  const ipc = stubIpc({
    split_statements: splitAtSemicolons,
    list_connections: [local, staging],
    running_connection_commands: [],
    language_server_state: { kind: "ready" },
    schema_tree: tree,
    table_columns: [],
    check_syntax: [],
    query_history: [],
    table_shape: { types: { id: "bigint" }, primary_key: ["id"] },
    preview_table: page,
    statement_risks: [],
    saved_tabs: { tabs: [], active: 0 },
    save_tabs: null,
    ...replies,
  });
  // The shell fills the window it is given, and the tabs it holds are drawn at
  // the top of it.
  const screen = await renderApp(
    <div className="h-screen">
      <AppShell />
    </div>,
  );
  // A hidden connection keeps its strip, so only the visible one is read.
  const tabs = () =>
    [
      ...document.querySelectorAll<HTMLElement>(
        '[role="tablist"][aria-label="Open tabs"] [role="tab"]',
      ),
    ].filter((tab) => tab.checkVisibility());
  const titles = () => tabs().map((tab) => tab.textContent?.trim());
  const selected = () =>
    tabs()
      .find((tab) => tab.getAttribute("aria-selected") === "true")
      ?.textContent.trim();
  const open = async (label: string) => {
    await screen.getByRole("button", { name: label, exact: true }).click();
    await expect.poll(titles).toEqual(["Query 1"]);
  };
  return { ipc, screen, titles, selected, open };
}

describe("AppShell", () => {
  it("lets the sidebar and the editor be dragged to another size, and put back", async () => {
    const { screen, open } = await shell();
    await open("Local");
    const sidebar = screen.getByRole("separator", { name: "Resize the sidebar" });
    const editor = screen.getByRole("separator", { name: "Resize the editor" });
    const width = () => document.querySelector("section")?.getBoundingClientRect().width;

    const before = width() as number;
    // Dropped a little way into the pane beside it, which is further right.
    await userEvent.dragAndDrop(sidebar, screen.getByRole("main"), {
      targetPosition: { x: 60, y: 100 },
    });
    await expect.poll(width).toBeGreaterThan(before);

    await sidebar.dblClick();
    await expect.poll(width).toBe(before);

    // The keyboard moves the line as well, once it has focus.
    const height = Number(editor.element().getAttribute("aria-valuenow"));
    await editor.click();
    await userEvent.keyboard("{ArrowDown}");
    await expect.element(editor).toHaveAttribute("aria-valuenow", String(height + 16));
    await editor.dblClick();
    await expect.element(editor).toHaveAttribute("aria-valuenow", String(height));
  });

  it("has nothing to query until a connection is chosen", async () => {
    const { screen } = await shell();

    await expect.element(screen.getByText("Select a connection to start querying.")).toBeVisible();
  });

  it("opens a query tab and the connection's tree when one is chosen", async () => {
    const { screen } = await shell();

    await screen.getByRole("button", { name: "Local", exact: true }).click();

    await expect.element(screen.getByRole("tab", { name: /Query 1/ })).toBeVisible();
    await expect.element(screen.getByText("shop")).toBeVisible();
  });

  it("opens another tab on ⌘T", async () => {
    const { titles, selected, open } = await shell();
    await open("Local");

    await userEvent.keyboard("{Meta>}t{/Meta}");

    await expect.poll(titles).toEqual(["Query 1", "Query 2"]);
    expect(selected()).toBe("Query 2");
  });

  it("moves between the tabs on ⌃Tab, and back on ⌃⇧Tab", async () => {
    const { selected, open } = await shell();
    await open("Local");
    await userEvent.keyboard("{Meta>}t{/Meta}");

    await userEvent.keyboard("{Control>}{Tab}{/Control}");
    await expect.poll(selected).toBe("Query 1");

    await userEvent.keyboard("{Control>}{Shift>}{Tab}{/Shift}{/Control}");
    await expect.poll(selected).toBe("Query 2");
  });

  it("opens a routine's definition, and a copy of it in a query tab to edit", async () => {
    const { ipc, screen, titles, selected, open } = await shell({
      schema_tree: {
        schemas: [
          {
            name: "shop",
            tables: [],
            sequences: [],
            types: [],
            routines: [{ name: "tidy", kind: "procedure", arguments: "", comment: null }],
          },
        ],
      },
      routine_definition: "CREATE OR REPLACE PROCEDURE shop.tidy()\n AS $$ SELECT 1 $$",
      execute_query: { columns: [], rows: [], truncated: false, elapsed_ms: 1 },
    });
    await open("Local");

    await screen.getByText("shop").click();
    await screen.getByText("Routines").click();
    await screen.getByText("tidy").click();

    await expect.poll(titles).toEqual(["Query 1", "shop.tidy()"]);
    await expect
      .element(screen.getByText("CREATE OR REPLACE PROCEDURE", { exact: false }))
      .toBeVisible();
    expect(ipc.sent("routine_definition")).toEqual({
      connection_id: "id-1",
      schema: "shop",
      name: "tidy",
      arguments: "",
    });

    await screen.getByRole("button", { name: "Edit in a query tab" }).click();

    await expect.poll(titles).toEqual(["Query 1", "shop.tidy()", "Edit shop.tidy()"]);
    expect(selected()).toBe("Edit shop.tidy()");
    await screen.getByRole("button", { name: "Run", exact: true }).click();
    await expect
      .poll(() => ipc.sent("execute_query")?.sql)
      .toBe("CREATE OR REPLACE PROCEDURE shop.tidy()\n AS $$ SELECT 1 $$");
  });

  it("opens the table a reader finds through ⌘O", async () => {
    const { screen, titles, open } = await shell();
    await open("Local");

    await userEvent.keyboard("{Meta>}o{/Meta}");
    await screen.getByRole("option", { name: /shop\.people/ }).click();

    await expect.poll(titles).toEqual(["Query 1", "shop.people"]);
  });

  describe("a foreign key", () => {
    const toPeople = {
      name: "orders_customer_fkey",
      from_schema: "shop",
      from_table: "orders",
      from_columns: ["customer"],
      to_schema: "shop",
      to_table: "people",
      to_columns: ["id"],
      optional: false,
      one_to_one: false,
      temporal: false,
    };
    const column = (name: string) => ({ name, type_name: "INT8", instant: false });
    const rows = (columns: string[], cells: number[]) => ({
      result: {
        columns: columns.map(column),
        rows: [cells],
        truncated: false,
        elapsed_ms: 1,
      },
      versions: ["900"],
    });

    async function orders(replies: Parameters<typeof stubIpc>[0] = {}) {
      const shown = await shell({
        saved_tabs: { tabs: [{ kind: "table", schema: "shop", table: "orders" }], active: 0 },
        preview_table: ({ table }) =>
          table === "orders" ? rows(["id", "customer"], [7, 4242]) : rows(["id"], [4242]),
        table_keys: ({ table }) =>
          table === "orders"
            ? { primary_key: [], foreign_keys: [toPeople], referenced_by: [] }
            : { primary_key: [], foreign_keys: [], referenced_by: [toPeople] },
        key_filter: ({ conditions }) =>
          conditions.map(({ column: name, value }) => `"${name}" = ${String(value)}`).join(" AND "),
        ...replies,
      });
      await shown.screen.getByRole("button", { name: "Local", exact: true }).click();
      await expect.poll(shown.titles).toEqual(["shop.orders"]);
      await expect.element(shown.screen.getByRole("img", { name: "Foreign key" })).toBeVisible();
      return shown;
    }

    it("leads to the row a cell references, and back to the rows that reference it", async () => {
      const { ipc, screen, titles, selected } = await orders();
      const filter = screen.getByRole("combobox", { name: "Filter" });
      await filter.fill("half a pred");

      await screen
        .getByRole("gridcell", { name: "4242", exact: true })
        .click({ modifiers: ["Meta"] });

      await expect.poll(selected).toBe("shop.people");
      await expect.element(filter).toHaveValue('"id" = 4242');
      await expect
        .poll(() => ipc.sent("preview_table"))
        .toMatchObject({ table: "people", filter: '"id" = 4242' });

      await screen.getByRole("gridcell", { name: "4242", exact: true }).click({ button: "right" });
      await screen.getByRole("menuitem", { name: "shop.orders by customer" }).click();

      // The tab that was already open, whose filter is no longer the one typed.
      await expect.poll(selected).toBe("shop.orders");
      expect(titles()).toEqual(["shop.orders", "shop.people"]);
      await expect.element(filter).toHaveValue('"customer" = 4242');
      await expect
        .poll(() => ipc.sent("preview_table"))
        .toMatchObject({ table: "orders", filter: '"customer" = 4242' });
    });

    it("keeps a tab opened while the filter is being written", async () => {
      let answer = (_filter: string) => {};
      const { ipc, screen, titles, selected } = await orders({
        key_filter: () => new Promise((resolve) => (answer = resolve)),
      });
      await screen
        .getByRole("gridcell", { name: "4242", exact: true })
        .click({ modifiers: ["Meta"] });
      await expect.poll(() => ipc.sent("key_filter")).toBeDefined();

      await screen.getByRole("button", { name: "New query tab" }).click();
      await expect.poll(() => titles().length).toBe(2);
      const before = titles();
      answer('"id" = 4242');

      await expect.poll(selected).toBe("shop.people");
      expect(titles()).toEqual([...before, "shop.people"]);
    });

    it("is followed from the keyboard, and only from a column that has one", async () => {
      const { screen, titles, selected } = await orders();

      await screen.getByRole("gridcell", { name: "7", exact: true }).click();
      await userEvent.keyboard("{Shift>}{Meta>}d{/Meta}{/Shift}");
      await screen.getByRole("gridcell", { name: "7", exact: true }).click({ modifiers: ["Meta"] });
      expect(titles()).toEqual(["shop.orders"]);

      await userEvent.keyboard("{ArrowRight}{Shift>}{Meta>}d{/Meta}{/Shift}");
      await expect.poll(selected).toBe("shop.people");
    });
  });

  it("opens a statement out of the log behind ⌘Y in a tab of its own", async () => {
    const { screen, titles, open } = await shell({
      query_history: [
        {
          id: 1,
          sql: "SELECT * FROM shop.people",
          ran_at: "2026-09-21T09:30:00.000Z",
          duration_ms: 4,
          row_count: 1,
          error: null,
          source: "reader",
        },
      ],
    });
    await open("Local");

    await userEvent.keyboard("{Meta>}y{/Meta}");
    await screen.getByRole("option", { name: /SELECT \* FROM shop\.people/ }).click();

    await expect.poll(titles).toEqual(["Query 1", "Query 2"]);
  });

  it("opens what an agent handed over on its connection, marked until the reader runs it", async () => {
    const { ipc, screen, titles, selected, open } = await shell({
      execute_query: { columns: [], rows: [], truncated: false, elapsed_ms: 1 },
    });
    await open("Local");

    ipc.emit("agent:handoff", {
      connection_id: "id-2",
      sql: "DELETE FROM orders",
      title: "Clean up",
    });

    // Staging comes to the front with it, holding only what was handed over.
    await expect.poll(titles).toEqual(["Clean upagent"]);
    const handed = screen.getByRole("tab", { name: "Clean up, written by an agent" });
    await expect.element(handed).toBeVisible();
    expect(ipc.calls.some((call) => call.command === "execute_query")).toBe(false);

    await screen.getByRole("button", { name: "Run", exact: true }).click();
    await expect.poll(() => ipc.sent("execute_query")?.sql).toBe("DELETE FROM orders");
    await expect.element(handed).not.toBeInTheDocument();
    expect(selected()).toBe("Clean up");
  });

  it("keeps a handed-over statement marked while the reader backs out of running it", async () => {
    const { ipc, screen, open } = await shell({
      statement_risks: [
        { statement: "DELETE FROM orders", hazard: "delete_without_where", targets: ["orders"] },
      ],
      execute_query: { columns: [], rows: [], truncated: false, elapsed_ms: 1 },
    });
    await open("Local");
    ipc.emit("agent:handoff", { connection_id: "id-1", sql: "DELETE FROM orders", title: null });
    const handed = screen.getByRole("tab", { name: "Query 2, written by an agent" });
    await expect.element(handed).toBeVisible();
    const run = screen.getByRole("button", { name: "Run", exact: true });
    const dialog = screen.getByRole("dialog", { name: "Run this statement?" });

    await run.click();
    await dialog.getByRole("button", { name: "Cancel" }).click();

    await expect.element(dialog).not.toBeInTheDocument();
    await expect.element(handed).toBeVisible();

    await run.click();
    await dialog.getByRole("button", { name: "Run" }).click();

    await expect.poll(() => ipc.sent("execute_query")?.sql).toBe("DELETE FROM orders");
    await expect.element(handed).not.toBeInTheDocument();
  });

  it("opens each of two statements handed over at once", async () => {
    const { ipc, titles, open } = await shell();
    await open("Local");

    ipc.emit("agent:handoff", { connection_id: "id-1", sql: "SELECT 1", title: null });
    ipc.emit("agent:handoff", { connection_id: "id-1", sql: "SELECT 2", title: null });

    await expect.poll(titles).toEqual(["Query 1", "Query 2agent", "Query 3agent"]);
  });

  it("opens the rows an agent shows on their connection, and the reader can take the query up", async () => {
    const { ipc, screen, titles, open } = await shell();
    await open("Local");

    ipc.emit("agent:shown", {
      connection_id: "id-2",
      title: "Refunds",
      summary: "One order was refunded twice.",
      sql: "SELECT id FROM refunds",
      result: {
        columns: [{ name: "id", type_name: "INT4", instant: false }],
        rows: [[41], [42]],
        truncated: false,
        elapsed_ms: 1,
      },
      marks: [{ rows: [1], note: "Refunded twice" }],
    });

    await expect
      .element(screen.getByRole("tab", { name: "Refunds, shown by an agent" }))
      .toHaveAttribute("aria-selected", "true");
    await expect.element(screen.getByText("One order was refunded twice.")).toBeVisible();
    await expect.element(screen.getByRole("button", { name: /Refunded twice/ })).toBeVisible();

    await screen.getByRole("button", { name: "Open the query" }).click();
    await expect.poll(titles).toEqual(["Refundsagent", "Refunds"]);
    expect(ipc.calls.some(({ command }) => command === "execute_query")).toBe(false);
  });

  describe("across a restart", () => {
    const saved = {
      tabs: [
        { kind: "sql" as const, title: "Orders", sql: "SELECT * FROM orders" },
        { kind: "table" as const, schema: "shop", table: "people" },
      ],
      active: 1,
    };

    it("reopens the tabs a connection had, with the one that was in front", async () => {
      const { ipc, screen, titles, selected } = await shell({ saved_tabs: saved });

      await screen.getByRole("button", { name: "Local", exact: true }).click();

      await expect.poll(titles).toEqual(["Orders", "shop.people"]);
      expect(selected()).toBe("shop.people");
      expect(ipc.sent("saved_tabs")).toEqual({ connection_id: "id-1" });
      await screen.getByRole("tab", { name: /Orders/ }).click();
      await expect.element(screen.getByText("SELECT * FROM orders")).toBeVisible();
    });

    it("puts what an agent hands over after what the connection had", async () => {
      const { ipc, titles, selected } = await shell({ saved_tabs: saved });

      ipc.emit("agent:handoff", { connection_id: "id-2", sql: "SELECT 1", title: "Handed" });

      await expect.poll(titles).toEqual(["Orders", "shop.people", "Handedagent"]);
      expect(selected()).toBe("Handedagent");
    });

    it("saves the tabs as they change, leaving out an agent's", async () => {
      const { ipc, titles, open } = await shell();
      await open("Local");

      await userEvent.keyboard("{Meta>}t{/Meta}");
      ipc.emit("agent:handoff", { connection_id: "id-1", sql: "SELECT 1", title: null });

      await expect.poll(titles).toEqual(["Query 1", "Query 2", "Query 3agent"]);
      await expect
        .poll(() => ipc.sent("save_tabs"))
        .toEqual({
          connection_id: "id-1",
          tabs: {
            tabs: [
              { kind: "sql", title: "Query 1", sql: "" },
              { kind: "sql", title: "Query 2", sql: "" },
            ],
            active: 0,
          },
        });
    });

    it("saves nothing over tabs that could not be read back", async () => {
      const { ipc, open } = await shell({
        saved_tabs: () => {
          throw { kind: "Database", message: "disk I/O error" };
        },
      });
      await open("Local");

      await userEvent.keyboard("{Meta>}t{/Meta}");
      await new Promise((resolve) => setTimeout(resolve, 600));

      expect(ipc.sent("save_tabs")).toBeUndefined();
    });
  });

  it("keeps the shortcuts quiet while a palette is in front", async () => {
    const { titles, open } = await shell();
    await open("Local");

    await userEvent.keyboard("{Meta>}o{/Meta}");
    await userEvent.keyboard("{Meta>}t{/Meta}");

    // A tab opened behind the palette would go unnoticed.
    expect(titles()).toEqual(["Query 1"]);
  });

  it("lists the shortcuts on ⌘?, before any connection is chosen", async () => {
    const { screen } = await shell();
    const help = screen.getByRole("dialog", { name: "Keyboard shortcuts" });

    await userEvent.keyboard("{Meta>}{Shift>}?{/Shift}{/Meta}");

    await expect.element(help).toBeVisible();
    await expect.element(help.getByText("Find a table by name and open it")).toBeVisible();
    await userEvent.keyboard("{Escape}");
    await expect.element(help).not.toBeInTheDocument();
  });

  it("lists the shortcuts from the rail too, and keeps them quiet behind it", async () => {
    const { screen, titles, open } = await shell();
    await open("Local");

    await screen.getByRole("button", { name: "Keyboard shortcuts" }).click();
    await expect.element(screen.getByRole("dialog", { name: "Keyboard shortcuts" })).toBeVisible();
    await userEvent.keyboard("{Meta>}t{/Meta}");

    expect(titles()).toEqual(["Query 1"]);
  });

  it("gives each connection its own tabs, and finds them again on the way back", async () => {
    const { screen, titles, open } = await shell();
    await open("Local");
    await userEvent.keyboard("{Meta>}t{/Meta}");
    await expect.poll(titles).toEqual(["Query 1", "Query 2"]);

    await screen.getByRole("button", { name: "Staging", exact: true }).click();
    await expect.poll(titles).toEqual(["Query 1"]);

    await screen.getByRole("button", { name: "Local", exact: true }).click();
    await expect.poll(titles).toEqual(["Query 1", "Query 2"]);
  });

  /** Opens shop.people through ⌘O and changes its one cell, without saving. */
  async function editPeople(screen: Awaited<ReturnType<typeof shell>>["screen"]) {
    await userEvent.keyboard("{Meta>}o{/Meta}");
    await screen.getByRole("option", { name: /shop\.people/ }).click();
    await screen.getByText("4242", { exact: true }).dblClick();
    await screen.getByRole("textbox", { name: "id" }).fill("2");
    await userEvent.keyboard("{Enter}");
    await expect.element(screen.getByText("1 unsaved change")).toBeVisible();
  }

  it("keeps what a connection's tabs hold while another connection is in front", async () => {
    const { screen, open } = await shell();
    await open("Local");
    await editPeople(screen);

    await screen.getByRole("button", { name: "Staging", exact: true }).click();
    await expect.element(screen.getByText("1 unsaved change")).not.toBeVisible();
    await screen.getByRole("button", { name: "Local", exact: true }).click();

    await expect.element(screen.getByText("1 unsaved change")).toBeVisible();
    await expect.element(screen.getByText("2", { exact: true })).toBeVisible();
  });

  /**
   * Opens shop.people showing `shows`, hides it with `hide`, and lets the
   * window come back after everything it read has gone stale. Returns how
   * many reads that sent; showing the tab again has to read each of its
   * queries afresh.
   */
  async function readsWhileHidden(
    shows: "rows" | "structure",
    hide: (screen: Awaited<ReturnType<typeof shell>>["screen"]) => Promise<void>,
  ) {
    const { ipc, screen, open } = await shell({ table_definition: definition });
    await open("Local");
    await userEvent.keyboard("{Meta>}o{/Meta}");
    await screen.getByRole("option", { name: /shop\.people/ }).click();
    if (shows === "structure") {
      await screen.getByRole("button", { name: "Structure" }).click();
      await expect.element(screen.getByText("No trigger.")).toBeVisible();
    } else {
      await expect.element(screen.getByText("4242", { exact: true })).toBeVisible();
    }
    const commands = ["preview_table", "table_shape", "table_definition"] as const;
    const reads = () =>
      Object.fromEntries(
        commands.map((command) => [
          command,
          ipc.calls.filter((call) => call.command === command).length,
        ]),
      ) as Record<(typeof commands)[number], number>;
    const before = reads();

    await hide(screen);
    // Long enough for the rows, the shape and the definition to have gone stale.
    const later = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 10 * 60_000);
    try {
      window.dispatchEvent(new Event("visibilitychange"));
      // Whatever the window's return would read, it would have asked for by now.
      await new Promise((resolve) => setTimeout(resolve, 100));
      const hidden = reads();

      await screen.getByRole("button", { name: "Local", exact: true }).click();
      await screen.getByRole("tab", { name: "shop.people" }).click();
      // Every query the view reads is read again, not just one of them.
      const shown =
        shows === "rows"
          ? (["preview_table", "table_shape"] as const)
          : (["table_definition"] as const);
      for (const command of shown) {
        await expect.poll(() => reads()[command]).toBeGreaterThan(hidden[command]);
      }
      return commands.reduce((sum, command) => sum + hidden[command] - before[command], 0);
    } finally {
      later.mockRestore();
    }
  }

  it("leaves a table behind another tab unread when the window comes back", async () => {
    const hidden = await readsWhileHidden("rows", async (screen) => {
      await screen.getByRole("tab", { name: "Query 1" }).click();
    });

    expect(hidden).toBe(0);
  });

  it("leaves a connection's tables unread while another connection is in front", async () => {
    const hidden = await readsWhileHidden("rows", async (screen) => {
      await screen.getByRole("button", { name: "Staging", exact: true }).click();
    });

    expect(hidden).toBe(0);
  });

  it("leaves a table's structure unread while it is out of sight", async () => {
    const hidden = await readsWhileHidden("structure", async (screen) => {
      await screen.getByRole("button", { name: "Staging", exact: true }).click();
    });

    expect(hidden).toBe(0);
  });

  it("asks before closing a tab that holds unsaved changes", async () => {
    const { screen, titles, open } = await shell();
    await open("Local");
    await editPeople(screen);
    const people = screen.getByRole("tab", { name: "shop.people, unsaved changes" });

    await people.click();
    await userEvent.keyboard("{Delete}");
    const asking = screen.getByRole("dialog", { name: "Close shop.people?" });
    await asking.getByRole("button", { name: "Keep editing" }).click();
    expect(titles()).toEqual(["Query 1", "shop.people"]);
    await expect.element(screen.getByText("1 unsaved change")).toBeVisible();
    // Back where the reader was when they asked to close it.
    await expect.element(people).toHaveFocus();

    await people.click();
    await userEvent.keyboard("{Delete}");
    await asking.getByRole("button", { name: "Discard changes" }).click();
    await expect.poll(titles).toEqual(["Query 1"]);
    // The tab that had focus is gone, so the one left in front takes it.
    await expect.element(screen.getByRole("tab", { name: "Query 1" })).toHaveFocus();
  });

  it("closes a table tab with nothing unsaved without asking", async () => {
    const { screen, titles, open } = await shell();
    await open("Local");
    await userEvent.keyboard("{Meta>}o{/Meta}");
    await screen.getByRole("option", { name: /shop\.people/ }).click();

    await screen.getByRole("tab", { name: "shop.people" }).click();
    await userEvent.keyboard("{Delete}");

    await expect.poll(titles).toEqual(["Query 1"]);
    expect(document.querySelector("dialog[open]")).toBeNull();
  });

  it("has nothing to query again once the connection in front is deleted", async () => {
    const { screen, open } = await shell({
      list_connections: () => [staging],
      delete_connection: null,
    });
    await open("Staging");

    await screen.getByLabelText("Staging actions").click();
    await screen.getByRole("button", { name: "Delete", exact: true }).click();
    await screen.getByRole("dialog").getByRole("button", { name: "Delete", exact: true }).click();

    await expect.element(screen.getByText("Select a connection to start querying.")).toBeVisible();
  });

  describe("a command that runs only while its connection is selected", () => {
    const tunnel = (connection: ConnectionRecord, command: string, whileSelected: boolean) => ({
      ...connection,
      command,
      command_while_selected: whileSelected,
    });
    const commands = (ipc: Awaited<ReturnType<typeof shell>>["ipc"]) =>
      ipc.calls
        .filter(({ command }) => command.endsWith("_connection_command"))
        .map(
          ({ command, args }) => `${command} ${(args as { connection_id: string }).connection_id}`,
        );

    it("starts on selecting it, and stops before the next one starts", async () => {
      let stopped = () => {};
      const { ipc, screen } = await shell({
        list_connections: [
          tunnel(local, "ssh -N -L 5432:a:5432 bastion", true),
          tunnel(staging, "ssh -N -L 5432:b:5432 bastion", true),
        ],
        run_connection_command: null,
        // Held, as the backend holds it until the process is gone.
        stop_connection_command: () =>
          new Promise<null>((resolve) => {
            stopped = () => resolve(null);
          }),
      });

      await screen.getByRole("button", { name: "Local", exact: true }).click();
      await expect.poll(() => commands(ipc)).toEqual(["run_connection_command id-1"]);

      await screen.getByRole("button", { name: "Staging", exact: true }).click();
      await expect
        .poll(() => commands(ipc))
        .toEqual(["run_connection_command id-1", "stop_connection_command id-1"]);
      // Both forward 5432, so the second waits for the first to let go of it.
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(commands(ipc)).toHaveLength(2);

      stopped();
      await expect.poll(() => commands(ipc).at(-1)).toBe("run_connection_command id-2");
    });

    it("does not start once the connection was told not to while it waited", async () => {
      let stopped = () => {};
      let whileSelected = true;
      const { ipc, screen } = await shell({
        list_connections: () => [
          tunnel(local, "ssh -N -L 5432:a:5432 bastion", true),
          tunnel(staging, "ssh -N -L 5432:b:5432 bastion", whileSelected),
        ],
        run_connection_command: null,
        stop_connection_command: () =>
          new Promise<null>((resolve) => {
            stopped = () => resolve(null);
          }),
        save_connection: () => {
          whileSelected = false;
          return "id-2";
        },
      });
      await screen.getByRole("button", { name: "Local", exact: true }).click();
      await screen.getByRole("button", { name: "Staging", exact: true }).click();
      await expect.poll(() => commands(ipc).at(-1)).toBe("stop_connection_command id-1");

      await screen.getByLabelText("Staging actions").click();
      await screen.getByRole("button", { name: "Edit", exact: true }).click();
      await screen.getByLabelText("Run it only while this connection is selected").click();
      await screen.getByRole("button", { name: "Save", exact: true }).click();
      await expect.poll(() => whileSelected).toBe(false);
      await expect.element(screen.getByText("Saved Staging")).toBeVisible();

      const before = ipc.calls.length;
      stopped();
      // Asked after, not necessarily last: the editor checks the syntax on its own time.
      await expect
        .poll(() =>
          ipc.calls.slice(before).some(({ command }) => command === "running_connection_commands"),
        )
        .toBe(true);
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(commands(ipc)).toEqual([
        "run_connection_command id-1",
        "stop_connection_command id-1",
      ]);
    });

    it("starts nothing after the one before would not stop", async () => {
      const { ipc, screen } = await shell({
        list_connections: [
          tunnel(local, "ssh -N -L 5432:a:5432 bastion", true),
          tunnel(staging, "ssh -N -L 5432:b:5432 bastion", true),
        ],
        run_connection_command: null,
        stop_connection_command: () => {
          throw { kind: "Shell", message: "the app is going away" };
        },
      });
      await screen.getByRole("button", { name: "Local", exact: true }).click();
      await expect.poll(() => commands(ipc)).toEqual(["run_connection_command id-1"]);

      await screen.getByRole("button", { name: "Staging", exact: true }).click();

      await expect.element(screen.getByText("Local: the app is going away")).toBeVisible();
      expect(commands(ipc)).toEqual([
        "run_connection_command id-1",
        "stop_connection_command id-1",
      ]);
    });

    it("is left alone when the connection runs it by hand", async () => {
      const { ipc, screen } = await shell({
        list_connections: [tunnel(local, "ssh -N bastion", false), staging],
      });

      await screen.getByRole("button", { name: "Local", exact: true }).click();
      await screen.getByRole("button", { name: "Staging", exact: true }).click();
      await screen.getByRole("button", { name: "Local", exact: true }).click();

      await expect
        .element(screen.getByRole("button", { name: "Run the command for Local" }))
        .toBeVisible();
      expect(commands(ipc)).toEqual([]);
    });

    it("says why it did not start", async () => {
      const { screen } = await shell({
        list_connections: [tunnel(local, "ssh -N bastion", true)],
        run_connection_command: () => {
          throw { kind: "Shell", message: "/bin/zsh: No such file or directory" };
        },
      });

      await screen.getByRole("button", { name: "Local", exact: true }).click();

      await expect
        .element(screen.getByText("Local: /bin/zsh: No such file or directory"))
        .toBeVisible();
    });
  });
});
