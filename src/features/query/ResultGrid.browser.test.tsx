import { describe, expect, it, vi } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";
import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import type { QueryResult } from "../../bindings/QueryResult";
import { renderApp, stubIpc } from "../../test/harness";
import { ResultGrid } from "./ResultGrid";

const document = { customer: { name: "Ada Lovelace", tags: ["first", "programmer"] } };

const result: QueryResult = {
  columns: [
    { name: "id", type_name: "INT8", instant: false },
    { name: "payload", type_name: "JSONB", instant: false },
  ],
  rows: [[1, document]],
  truncated: false,
  elapsed_ms: 1,
};

async function grid() {
  // The virtualizer draws rows only into a scroller with a height.
  return renderApp(
    <div style={{ height: 200, width: 400 }}>
      <ResultGrid result={result} connectionId="c1" />
    </div>,
  );
}

describe("ResultGrid", () => {
  it("shows a value the cell cuts short in full, with its nesting", async () => {
    const screen = await grid();

    await userEvent.hover(screen.getByText(/^\{"customer"/));

    const peek = screen.getByRole("tooltip");
    await expect.element(peek).toBeVisible();
    expect(peek.element().textContent).toBe(JSON.stringify(document, null, 2));

    await userEvent.keyboard("{Escape}");
    await expect.element(peek).not.toBeInTheDocument();
  });

  it("opens the selected cell in full on Space, and ties the view to the cell", async () => {
    const screen = await grid();
    const cell = screen.getByText(/^\{"customer"/);

    // Reached by the keyboard: a pointer resting on the cell opens the view
    // too, and Space would then close it.
    await screen.getByText("1", { exact: true }).click();
    await expect.element(screen.getByRole("grid")).toHaveFocus();
    await userEvent.keyboard("{ArrowRight} ");

    const peek = screen.getByRole("tooltip");
    await expect.element(peek).toBeVisible();
    await expect.element(cell).toHaveAttribute("aria-describedby", peek.element().id);

    await userEvent.keyboard(" ");
    await expect.element(peek).not.toBeInTheDocument();
  });

  it("leaves Space to a cell being edited", async () => {
    const screen = await renderApp(
      <div style={{ height: 200, width: 400 }}>
        <ResultGrid
          result={result}
          editing={{ pendingValue: () => undefined, onEdit: () => {} }}
          connectionId="c1"
        />
      </div>,
    );

    await screen.getByText("1", { exact: true }).dblClick();
    await userEvent.keyboard(" 2");

    await expect.element(screen.getByRole("textbox", { name: "id" })).toHaveValue("1 2");
    expect(screen.getByRole("tooltip").query()).toBeNull();
  });

  it("leaves a value the cell shows whole alone", async () => {
    const screen = await grid();

    await userEvent.hover(screen.getByText("1", { exact: true }));
    // Past the delay a cut-short value would open after.
    await new Promise((resolve) => setTimeout(resolve, 600));

    expect(screen.getByRole("tooltip").query()).toBeNull();
  });

  it("moves the selection with the arrows and stops at the edges", async () => {
    const screen = await renderApp(
      <div style={{ height: 200, width: 400 }}>
        <ResultGrid
          result={{
            ...result,
            rows: [
              [1, "a"],
              [2, "b"],
            ],
          }}
          connectionId="c1"
        />
      </div>,
    );
    const selected = () =>
      screen.getByRole("grid").element().querySelector('[aria-selected="true"]')?.textContent;

    await screen.getByText("1", { exact: true }).click();
    await userEvent.keyboard("{ArrowRight}");
    expect(selected()).toBe("a");
    await userEvent.keyboard("{ArrowRight}{ArrowDown}");
    expect(selected()).toBe("b");
    await userEvent.keyboard("{ArrowDown}{ArrowLeft}{ArrowLeft}");
    expect(selected()).toBe("2");
    await userEvent.keyboard("{ArrowUp}{ArrowUp}");
    expect(selected()).toBe("1");
  });

  it("draws the rows scrolled to, and keeps the row the arrows reach clear of the header", async () => {
    const screen = await renderApp(
      <div style={{ height: 200, width: 400 }}>
        <ResultGrid
          result={{
            ...result,
            rows: Array.from({ length: 500 }, (_, index) => [index + 1, `row ${index + 1}`]),
          }}
          connectionId="c1"
        />
      </div>,
    );
    const scroller = screen.getByRole("grid").element();
    const header = scroller.querySelector('[role="columnheader"]') as HTMLElement;
    /** Whether the cell sits wholly in the part of the grid the header leaves visible. */
    const inView = (text: string) => {
      const cell = screen.getByText(text, { exact: true }).element().getBoundingClientRect();
      const view = scroller.getBoundingClientRect();
      return (
        cell.top >= header.getBoundingClientRect().bottom - 1 && cell.bottom <= view.bottom + 1
      );
    };

    expect(screen.getByText("row 400", { exact: true }).elements()).toEqual([]);
    scroller.scrollTop = 400 * 28;
    await expect.element(screen.getByText("row 400", { exact: true })).toBeInTheDocument();

    scroller.scrollTop = 0;
    await screen.getByText("row 1", { exact: true }).click();
    await userEvent.keyboard("{Meta>}{ArrowDown}{/Meta}");
    await expect.poll(() => inView("row 500")).toBe(true);
    await userEvent.keyboard("{Meta>}{ArrowUp}{/Meta}");
    await expect.poll(() => inView("row 1")).toBe(true);
  });

  it("copies the selected cell as the grid writes it", async () => {
    const written = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    try {
      const screen = await grid();

      await screen.getByText(/^\{"customer"/).click();
      // ⌘C on a Mac, and Control-C everywhere else.
      for (const key of ["Meta", "Control"]) {
        written.mockClear();
        await userEvent.keyboard(`{${key}>}c{/${key}}`);
        expect(written).toHaveBeenCalledWith(JSON.stringify(document));
      }
    } finally {
      written.mockRestore();
    }
  });

  it("widens a column dragged wider, and fits it again on a double-click", async () => {
    const screen = await grid();
    const header = screen.getByRole("columnheader", { name: /^id/ });
    const width = () => header.element().getBoundingClientRect().width;
    const fitted = width();

    // Dropped on the header row, since the point lies over the next column.
    const headers = screen.getByRole("row").first();
    await userEvent.dragAndDrop(screen.getByRole("separator", { name: "Resize id" }), headers, {
      targetPosition: { x: fitted + 80, y: 5 },
    });
    await expect.poll(width).toBeGreaterThan(fitted + 40);

    await screen.getByRole("separator", { name: "Resize id" }).dblClick();
    await expect.poll(width).toBe(fitted);
  });

  describe("a range", () => {
    const people: QueryResult = {
      columns: [
        { name: "id", type_name: "INT4", instant: false },
        { name: "name", type_name: "TEXT", instant: false },
        { name: "note", type_name: "TEXT", instant: false },
      ],
      rows: [
        [1, "Ada", null],
        [2, "Grace", "it's"],
        [3, "Edsger", "x"],
      ],
      truncated: false,
      elapsed_ms: 1,
    };

    async function peopleGrid(props: Partial<Parameters<typeof ResultGrid>[0]> = {}) {
      return renderApp(
        <div style={{ height: 300, width: 600 }}>
          <ResultGrid result={people} connectionId="c1" {...props} />
        </div>,
      );
    }

    const selectedTexts = (screen: Awaited<ReturnType<typeof peopleGrid>>) =>
      [...screen.getByRole("grid").element().querySelectorAll('[aria-selected="true"]')].map(
        (cell) => cell.textContent,
      );

    async function copied(action: () => Promise<unknown>): Promise<string | undefined> {
      const written = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
      try {
        await action();
        return written.mock.calls.at(-1)?.[0];
      } finally {
        written.mockRestore();
      }
    }

    it("is stretched with a shift-click and copied as rows of tab-separated cells", async () => {
      const screen = await peopleGrid();

      await screen.getByText("Ada").click();
      await screen.getByText("x", { exact: true }).click({ modifiers: ["Shift"] });

      expect(selectedTexts(screen)).toEqual(["Ada", "NULL", "Grace", "it's", "Edsger", "x"]);
      const text = await copied(() => userEvent.keyboard("{Meta>}c{/Meta}"));
      expect(text).toBe("Ada\t\nGrace\tit's\nEdsger\tx");
    });

    it("is stretched with shift and the arrows, to the edge with ⌘", async () => {
      const screen = await peopleGrid();

      await screen.getByText("1", { exact: true }).click();
      await userEvent.keyboard("{Shift>}{ArrowRight}{/Shift}");
      expect(selectedTexts(screen)).toEqual(["1", "Ada"]);
      await userEvent.keyboard("{Meta>}{Shift>}{ArrowDown}{/Shift}{/Meta}");
      expect(selectedTexts(screen)).toEqual(["1", "Ada", "2", "Grace", "3", "Edsger"]);

      // An arrow alone starts over from the cell the range began at.
      await userEvent.keyboard("{ArrowRight}");
      expect(selectedTexts(screen)).toEqual(["Ada"]);
    });

    it("is stretched by dragging across the cells", async () => {
      const screen = await peopleGrid();

      await userEvent.dragAndDrop(
        screen.getByText("1", { exact: true }),
        screen.getByText("Grace"),
      );

      expect(selectedTexts(screen)).toEqual(["1", "Ada", "2", "Grace"]);
    });

    it("takes every cell on ⌘A, and copies them with their headers from the menu", async () => {
      const screen = await peopleGrid();

      await screen.getByText("Ada").click();
      await userEvent.keyboard("{Meta>}a{/Meta}");
      expect(selectedTexts(screen)).toHaveLength(9);

      await screen.getByText("Grace").click({ button: "right" });
      const text = await copied(() =>
        screen.getByRole("menuitem", { name: "Copy with headers" }).click(),
      );
      expect(text).toBe("id\tname\tnote\n1\tAda\t\n2\tGrace\tit's\n3\tEdsger\tx");
      await expect.element(screen.getByRole("menu")).not.toBeInTheDocument();
      await expect.element(screen.getByRole("grid")).toHaveFocus();
    });

    it("starts over at a cell right-clicked outside it", async () => {
      const screen = await peopleGrid();

      await screen.getByText("Ada").click();
      await screen.getByText("Grace").click({ modifiers: ["Shift"] });
      await screen.getByText("Edsger").click({ button: "right" });

      expect(selectedTexts(screen)).toEqual(["Edsger"]);
      const text = await copied(() =>
        screen.getByRole("menuitem", { name: "Copy as Markdown" }).click(),
      );
      expect(text).toBe("| name |\n| --- |\n| Edsger |");
    });

    it("leads from the row right-clicked, not the one the range starts at", async () => {
      const opened: string[] = [];
      const lead = (by: string) => (row: readonly unknown[]) => [
        { label: `shop.${by}`, open: () => opened.push(`${by} of ${String(row[1])}`) },
      ];
      const screen = await peopleGrid({
        relations: {
          references: new Map(),
          referenced: (row, column) => (column === "name" ? lead("teams")(row) : []),
          referencing: lead("orders"),
        },
      });

      await screen.getByText("1", { exact: true }).click();
      await screen.getByText("Edsger").click({ modifiers: ["Shift"] });
      for (const by of ["orders", "teams"]) {
        await screen.getByText("Grace").click({ button: "right" });
        await screen.getByRole("menuitem", { name: `shop.${by}` }).click();
      }

      expect(opened).toEqual(["orders of Grace", "teams of Grace"]);
    });

    it("is shared with agents, nothing around it, and says why when it is not", async () => {
      let refused = false;
      const ipc = stubIpc({
        share_cells: () => {
          if (refused) throw { kind: "Conflict", message: "this connection is not open to agents" };
          return null;
        },
      });
      const screen = await peopleGrid({
        table: { schema: "public", table: "people" },
        editing: {
          pendingValue: (row, column) => (row === 1 && column === "name" ? "Hopper" : undefined),
          onEdit: () => {},
        },
      });
      const share = async () => {
        await screen.getByText("Hopper").click({ button: "right" });
        await screen.getByRole("menuitem", { name: "Share with agents" }).click();
      };

      await screen.getByText("Ada").click();
      await screen.getByText("Hopper").click({ modifiers: ["Shift"] });
      await share();

      await expect.element(screen.getByText(/^Shared 2 rows with agents/)).toBeVisible();
      expect(ipc.sent("share_cells")).toMatchObject({
        connection_id: "c1",
        source: { kind: "table", schema: "public", table: "people" },
        columns: [{ name: "name" }],
        rows: [["Ada"], ["Hopper"]],
        unsaved: true,
      });

      refused = true;
      await share();
      await expect
        .element(screen.getByText("Not shared: this connection is not open to agents"))
        .toBeVisible();
    });

    const connection = (config: ConnectionRecord["config"]): ConnectionRecord => ({
      id: "c1",
      label: "Local",
      config,
      command: null,
      command_while_selected: false,
      time_zone: null,
      production: false,
      open_to_agents: false,
      agent_scan_limit: null,
      created_at: "2026-09-20T00:00:00Z",
    });
    const postgres = {
      kind: "postgres",
      host: "localhost",
      port: 5432,
      database: "shop",
      username: "admin",
    } as const;

    it("is copied as an INSERT only when the rows are a PostgreSQL table's", async () => {
      const table = { schema: "public", table: "people" };

      stubIpc({
        list_connections: [
          connection({
            kind: "bigquery",
            project_id: "p",
            location: "US",
            credentials: { source: "adc" },
          }),
        ],
      });
      const bare = await peopleGrid({ table });
      await bare.getByText("Ada").click({ button: "right" });
      await expect.element(bare.getByRole("menuitem", { name: "Copy as JSON" })).toBeVisible();
      expect(bare.getByRole("menuitem", { name: "Copy as INSERT" }).query()).toBeNull();
      await userEvent.keyboard("{Escape}");
      await bare.unmount();

      const ipc = stubIpc({
        list_connections: [connection(postgres)],
        insert_statement: "INSERT …;",
      });
      const screen = await peopleGrid({ table });
      await screen.getByText("2", { exact: true }).click();
      await screen.getByText("it's").click({ modifiers: ["Shift"] });
      await screen.getByText("Grace").click({ button: "right" });
      const written = vi.spyOn(navigator.clipboard, "write").mockResolvedValue();
      try {
        await screen.getByRole("menuitem", { name: "Copy as INSERT" }).click();
        const blob = await written.mock.calls[0]?.[0][0]?.getType("text/plain");
        expect(await blob?.text()).toBe("INSERT …;");
      } finally {
        written.mockRestore();
      }
      expect(ipc.sent("insert_statement")).toEqual({
        ...table,
        columns: people.columns,
        rows: [[2, "Grace", "it's"]],
        typed: [[false, false, false]],
      });
    });

    it("says why an INSERT was not copied", async () => {
      stubIpc({
        list_connections: [connection(postgres)],
        insert_statement: () => {
          throw { kind: "Validation", message: "no such rows" };
        },
      });
      const screen = await peopleGrid({ table: { schema: "public", table: "people" } });
      await screen.getByText("Ada").click({ button: "right" });
      await screen.getByRole("menuitem", { name: "Copy as INSERT" }).click();
      await expect.element(screen.getByText("Not copied: no such rows")).toBeVisible();
    });

    it("says so when the clipboard refuses the copy", async () => {
      const written = vi
        .spyOn(navigator.clipboard, "writeText")
        .mockRejectedValue(new Error("Document is not focused."));
      try {
        const screen = await peopleGrid();
        await screen.getByText("Ada").click();
        await userEvent.keyboard("{Meta>}c{/Meta}");
        await expect
          .element(screen.getByText("Not copied: Document is not focused."))
          .toBeVisible();
      } finally {
        written.mockRestore();
      }
    });

    it("saves every row, not only the selected ones, and says when there are more", async () => {
      // The dialog and the write are the backend's; what is handed to them is the grid's.
      const ipc = stubIpc({ save_text_file: "people.csv" });
      const screen = await peopleGrid({
        result: { ...people, truncated: true },
        fileName: "people",
      });

      await screen.getByText("Ada").click({ button: "right" });
      await screen.getByRole("menuitem", { name: "Save all as CSV…" }).click();

      await expect
        .poll(() => ipc.sent("save_text_file"))
        .toEqual({
          name: "people",
          extension: "csv",
          contents: "id,name,note\n1,Ada,\n2,Grace,it's\n3,Edsger,x",
        });
      await expect
        .element(
          screen.getByText("Saved 3 rows to people.csv — only the rows shown, not all there are."),
        )
        .toBeVisible();
    });
  });
});
