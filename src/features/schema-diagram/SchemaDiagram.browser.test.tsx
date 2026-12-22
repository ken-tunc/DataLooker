import { page, userEvent } from "vite-plus/test/browser";
import { describe, expect, it, vi } from "vite-plus/test";
import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import type { SchemaDiagram } from "../../bindings/SchemaDiagram";
import { type Replies, renderApp, stubIpc } from "../../test/harness";
import { AppShell } from "../shell/AppShell";

const postgres: ConnectionRecord = {
  id: "c1",
  label: "Shop",
  command: null,
  command_while_selected: false,
  production: false,
  open_to_agents: false,
  agent_scan_limit: null,
  time_zone: null,
  created_at: "2026-01-01 00:00:00",
  config: { kind: "postgres", host: "localhost", port: 5432, database: "shop", username: "me" },
};
const bigquery: ConnectionRecord = {
  ...postgres,
  config: {
    kind: "bigquery",
    project_id: "p",
    location: "US",
    credentials: { source: "gcloud", account: null },
  },
};

const column = (name: string, primary_key = false) => ({
  name,
  data_type: "bigint",
  nullable: false,
  primary_key,
});
const diagram: SchemaDiagram = {
  tables: [
    { schema: "crm", name: "customers", columns: [column("id", true)] },
    { schema: "shop", name: "logs", columns: [column("line")] },
    {
      schema: "shop",
      name: "orders",
      columns: [column("id", true), column("customer_id"), column("note")],
    },
  ],
  foreign_keys: [
    {
      name: "ordered_by",
      from_schema: "shop",
      from_table: "orders",
      from_columns: ["customer_id"],
      to_schema: "crm",
      to_table: "customers",
      to_columns: ["id"],
      optional: false,
      one_to_one: false,
      temporal: false,
    },
  ],
};

async function shell(connection = postgres, replies: Replies = {}) {
  const ipc = stubIpc({
    list_connections: [connection],
    running_connection_commands: [],
    saved_tabs: { tabs: [], active: 0 },
    save_tabs: null,
    transaction_state: "idle",
    schema_tree: {
      schemas: [
        {
          name: "shop",
          sequences: [],
          types: [],
          routines: [],
          tables: [{ name: "orders", kind: "table", comment: null }],
        },
      ],
    },
    schema_diagram: diagram,
    ...replies,
  });
  const screen = await renderApp(
    <div className="h-screen">
      <AppShell />
    </div>,
  );
  await screen.getByRole("button", { name: /^Shop/ }).first().click();
  return { ipc, screen };
}

async function drawn(replies: Replies = {}) {
  const { ipc, screen } = await shell(postgres, replies);
  await screen.getByRole("button", { name: "Draw shop as a diagram" }).click();
  const graph = screen.getByRole("group", { name: "Diagram of shop" });
  await expect.element(graph).toBeVisible();
  return { ipc, screen, graph };
}

describe("a schema's diagram", () => {
  it("draws the tables, those of another schema by its name, and the key between them", async () => {
    const { ipc, screen, graph } = await drawn();

    await expect
      .element(screen.getByRole("tab", { name: "shop diagram" }))
      .toHaveAttribute("aria-selected", "true");
    expect(ipc.sent("schema_diagram")).toEqual({ connection_id: "c1", schema: "shop" });
    await expect.element(graph.getByRole("group", { name: "crm.customers" })).toBeVisible();
    await expect
      .element(graph.getByRole("group", { name: "orders" }))
      .toMatchTextContent(/customer_id/);
    await expect
      .element(
        graph.getByRole("img", {
          name: "ordered_by: orders (customer_id) → customers (id)",
        }),
      )
      .toBeInTheDocument();
  });

  it("narrows to the keys and to the tables that are joined", async () => {
    const { screen, graph } = await drawn();
    await expect.element(graph.getByText("note", { exact: true })).toBeVisible();

    await screen.getByRole("checkbox", { name: "Keys only" }).click();
    await expect.element(graph.getByText("note", { exact: true })).not.toBeInTheDocument();
    await expect.element(graph.getByText("customer_id", { exact: true })).toBeVisible();

    await screen.getByRole("checkbox", { name: "Unrelated tables" }).click();
    await expect.element(graph.getByRole("group", { name: "logs" })).not.toBeInTheDocument();
    await expect.element(screen.getByText("2 tables · 1 foreign key")).toBeVisible();
  });

  it("comes back into view when it is narrowed after being moved away", async () => {
    const { screen, graph } = await drawn();
    // Drawn only once measured, which is when it can be moved.
    await expect.element(graph.getByRole("group", { name: "orders" })).toBeVisible();
    const inView = () => {
      const seen = graph.element().getBoundingClientRect();
      const box = graph.getByRole("group", { name: "orders" }).element().getBoundingClientRect();
      return box.top >= seen.top && box.bottom <= seen.bottom;
    };
    // The wheel is listened to from an effect, which can run after the tables are
    // seen, so one that nothing heard is sent again.
    await expect
      .poll(() => {
        graph.element().dispatchEvent(new WheelEvent("wheel", { deltaY: 5000, cancelable: true }));
        return inView();
      })
      .toBe(false);

    await screen.getByRole("checkbox", { name: "Keys only" }).click();

    await expect.poll(inView).toBe(true);
  });

  it("keeps its buttons in reach in the smallest window", async () => {
    await page.viewport(800, 600);
    try {
      const { screen, graph } = await drawn();
      for (const name of ["Copy as Mermaid", "Save as SVG…"]) {
        const button = screen.getByRole("button", { name }).element();
        expect(button.getBoundingClientRect().right).toBeLessThanOrEqual(800);
      }
      expect(graph.element().getBoundingClientRect().height).toBeGreaterThan(300);
    } finally {
      await page.viewport(1280, 800);
    }
  });

  it("opens a table from its name, by pointer and by keyboard", async () => {
    const { screen, graph } = await drawn({
      preview_table: () => {
        throw { kind: "Database", message: "not here" };
      },
    });

    await graph.getByRole("button", { name: "Open shop.logs" }).click();
    await expect
      .element(screen.getByRole("tab", { name: "shop.logs" }))
      .toHaveAttribute("aria-selected", "true");

    await screen.getByRole("tab", { name: "shop diagram" }).click();
    (graph.getByRole("button", { name: "Open crm.customers" }).element() as SVGGElement).focus();
    await userEvent.keyboard("{Enter}");
    await expect
      .element(screen.getByRole("tab", { name: "crm.customers" }))
      .toHaveAttribute("aria-selected", "true");
  });

  it("saves a file that needs no stylesheet, whatever the reader's zoom", async () => {
    const { ipc, screen, graph } = await drawn({ save_text_file: "shop diagram.svg" });
    await screen.getByRole("button", { name: "Zoom in" }).click();

    await screen.getByRole("button", { name: "Save as SVG…" }).click();

    await expect.element(screen.getByText("Saved the diagram to shop diagram.svg.")).toBeVisible();
    const sent = ipc.sent("save_text_file")!;
    expect(sent).toMatchObject({ name: "shop diagram", extension: "svg" });
    const file = new DOMParser().parseFromString(sent.contents, "image/svg+xml");
    expect(file.querySelector("parsererror")).toBeNull();
    expect(sent.contents).not.toMatch(/oklch|oklab|color-mix|rgba|class=/);
    expect(file.querySelector("svg > g")?.getAttribute("transform")).toBe("translate(24 24)");
    const name = [...file.querySelectorAll("text")].find((text) => text.textContent === "orders");
    expect(name?.getAttribute("font-size")).toBe("13px");
    expect(name?.getAttribute("fill")).toMatch(/^rgb\(/);
    // What is on screen is left as it was.
    await expect.element(graph.getByRole("button", { name: "Open shop.orders" })).toBeVisible();
  });

  it("copies the diagram as it is narrowed", async () => {
    const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    const { screen } = await drawn();
    await screen.getByRole("checkbox", { name: "Unrelated tables" }).click();

    await screen.getByRole("button", { name: "Copy as Mermaid" }).click();

    await expect.element(screen.getByText("Copied the diagram as Mermaid.")).toBeVisible();
    const text = write.mock.calls[0]![0];
    expect(text).toContain('"crm.customers" ||--o{ "shop.orders" : "ordered_by"');
    expect(text).not.toContain("logs");
    write.mockRestore();
  });

  it("is not offered where there are no keys to read", async () => {
    const { screen } = await shell(bigquery);
    await expect.element(screen.getByRole("button", { name: /^shop/ })).toBeVisible();
    expect(screen.getByRole("button", { name: /diagram/ }).elements()).toEqual([]);
  });
});
