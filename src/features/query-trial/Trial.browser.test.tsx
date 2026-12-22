import { describe, expect, it } from "vite-plus/test";
import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import type { Trial } from "../../bindings/Trial";
import { type Replies, renderApp, splitAtSemicolons, stubIpc } from "../../test/harness";
import { AppShell } from "../shell/AppShell";
import { editor as monaco } from "../sql-editor/monaco";

const postgres: ConnectionRecord = {
  id: "c1",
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
  time_zone: "Asia/Tokyo",
  production: false,
  open_to_agents: true,
  agent_scan_limit: null,
  created_at: "2026-09-20T00:00:00Z",
};

const bigquery: ConnectionRecord = {
  ...postgres,
  config: { kind: "bigquery", project_id: "p", location: "US", credentials: { source: "adc" } },
};

const update: Trial = {
  schema: "public",
  table: "orders",
  columns: [
    { name: "id", type_name: "INT4", instant: false },
    { name: "note", type_name: "TEXT", instant: false },
    { name: "shipped_at", type_name: "TIMESTAMPTZ", instant: true },
  ],
  primary_key: ["id"],
  changed_columns: [2],
  rows: [
    {
      before: [7, "gift", null],
      after: [7, "gift", "2026-12-22 0:00:00.0 +00:00:00"],
      changed: [2],
    },
  ],
  inserted: 0,
  updated: 1,
  unchanged: 0,
  deleted: 0,
  also: [{ schema: "public", table: "audit", inserted: 1, updated: 0, deleted: 0 }],
  elapsed_ms: 3,
};

const SQL = "UPDATE orders SET shipped_at = now() WHERE id = 7";

async function shell(connection: ConnectionRecord, replies: Replies = {}) {
  const ipc = stubIpc({
    split_statements: splitAtSemicolons,
    list_connections: [connection],
    running_connection_commands: [],
    language_server_state: { kind: "ready" },
    schema_tree: { schemas: [] },
    check_syntax: [],
    query_history: [],
    transaction_state: "idle",
    try_change: update,
    ...replies,
  });
  const screen = await renderApp(
    <div className="h-screen">
      <AppShell />
    </div>,
  );
  await screen.getByRole("button", { name: connection.label, exact: true }).click();
  await expect.poll(() => monaco.getEditors().length).toBe(1);
  monaco.getEditors()[0]!.setValue(SQL);
  return { ipc, screen };
}

describe("trying a change", () => {
  it("says what a trial does before it runs, then shows each row's two sides", async () => {
    const { ipc, screen } = await shell(postgres);

    await screen.getByRole("button", { name: "Try", exact: true }).click();

    const dialog = screen.getByRole("dialog", { name: "Try this statement?" });
    await expect.element(dialog.getByText(/locks the rows it changes/)).toBeVisible();
    await expect.element(dialog.getByText(/does not give back the numbers/)).toBeVisible();
    expect(ipc.sent("try_change")).toBeUndefined();

    await dialog.getByRole("button", { name: "Try and roll back" }).click();

    await expect
      .element(screen.getByText(/It would update 1 row in public\.orders\./))
      .toBeVisible();
    await expect
      .element(screen.getByText(/It would also insert 1 row in public\.audit\./))
      .toBeVisible();
    expect(ipc.sent("try_change")).toMatchObject({ connection_id: "c1", sql: SQL });
    expect(ipc.sent("execute_query")).toBeUndefined();

    const table = screen.getByRole("table", { name: "Rows it would change" });
    const lines = () =>
      [...table.element().querySelectorAll("tbody tr")].map((line) =>
        [...line.querySelectorAll("td")].map((cell) => cell.textContent),
      );
    // The unchanged note is out of the way, and the time is in the connection's zone.
    expect(lines()).toEqual([
      ["7", "NULL"],
      ["7", "2026-12-22 09:00:00+09"],
    ]);
    await screen.getByRole("checkbox", { name: "All columns" }).click();
    expect(lines()[0]).toEqual(["7", "gift", "NULL"]);
  });

  it("starts on Enter off production", async () => {
    const { screen } = await shell(postgres);

    await screen.getByRole("button", { name: "Try", exact: true }).click();

    await expect.element(screen.getByRole("button", { name: "Try and roll back" })).toHaveFocus();
  });

  it("runs nothing when the reader backs out", async () => {
    const { ipc, screen } = await shell(postgres);

    await screen.getByRole("button", { name: "Try", exact: true }).click();
    await screen.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();

    await expect.element(screen.getByText("Run a query to see its rows.")).toBeVisible();
    expect(ipc.sent("try_change")).toBeUndefined();
  });

  it("warns on production, where Enter does not start it", async () => {
    const { screen } = await shell({ ...postgres, production: true });

    await screen.getByRole("button", { name: "Try", exact: true }).click();

    const dialog = screen.getByRole("dialog");
    await expect
      .element(dialog.getByRole("alert"))
      .toHaveTextContent("This connection is marked production.");
    await expect.element(dialog.getByRole("button", { name: "Cancel" })).toHaveFocus();
  });

  it("says why when the statement would fail", async () => {
    const { screen } = await shell(postgres, {
      try_change: () => {
        throw { kind: "Conflict", message: "another session holds a lock it needs" };
      },
    });

    await screen.getByRole("button", { name: "Try", exact: true }).click();
    await screen.getByRole("button", { name: "Try and roll back" }).click();

    await expect.element(screen.getByText(/another session holds a lock/)).toBeVisible();
  });

  it("is not offered on BigQuery, which cannot take a statement back", async () => {
    const { screen } = await shell(bigquery);

    await expect.element(screen.getByRole("button", { name: "Run", exact: true })).toBeVisible();
    expect(screen.getByRole("button", { name: "Try", exact: true }).query()).toBeNull();
  });
});
