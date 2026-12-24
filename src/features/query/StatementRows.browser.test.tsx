import { describe, expect, it, vi } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";
import type { QueryResult } from "../../bindings/QueryResult";
import { renderApp, stubIpc } from "../../test/harness";
import { sortedOrder } from "./arrange";
import { rowsInTimeZone } from "./cell";
import { Results } from "./Results";
import { StatementRows } from "./StatementRows";

// Watched, to tell when the rows are read or sorted again: a result can hold
// hundreds of thousands.
vi.mock("./cell", async (original) => {
  const cell = await original<typeof import("./cell")>();
  return { ...cell, rowsInTimeZone: vi.fn(cell.rowsInTimeZone) };
});
vi.mock("./arrange", async (original) => {
  const arrange = await original<typeof import("./arrange")>();
  return { ...arrange, sortedOrder: vi.fn(arrange.sortedOrder) };
});

const orders: QueryResult = {
  columns: [
    { name: "id", type_name: "INT4", instant: false },
    // A join's second `id`.
    { name: "id", type_name: "NUMERIC", instant: false },
    { name: "customer", type_name: "TEXT", instant: false },
  ],
  rows: [
    [1, "10", "Grace"],
    [2, "9.5", "Ada"],
    [3, null, "Edsger"],
    [4, "100", "Adele"],
  ],
  truncated: false,
  elapsed_ms: 1,
};

async function show(result: QueryResult = orders) {
  const screen = await renderApp(
    <div style={{ height: 300, width: 700 }}>
      <Results
        ran={{ kind: "rows", statements: ["SELECT"], results: [result], error: null }}
        connectionId="c1"
      />
    </div>,
  );
  const grid = screen.getByRole("grid");
  return {
    screen,
    grid,
    search: screen.getByRole("searchbox", { name: "Search the rows" }),
    header: (at: number) => screen.getByRole("columnheader").nth(at),
    /** The first column of each row drawn. */
    ids: () =>
      [...grid.element().querySelectorAll('[role="row"] > [role="gridcell"]:first-child')].map(
        (cell) => cell.textContent,
      ),
    selected: () =>
      [...grid.element().querySelectorAll('[aria-selected="true"]')].map(
        (cell) => cell.textContent,
      ),
  };
}

describe("a statement's rows", () => {
  it("are neither read nor sorted again for a search", async () => {
    const { header, ids, search } = await show();
    await header(1).getByRole("button").click();
    await expect.poll(ids).toEqual(["2", "1", "4", "3"]);
    vi.mocked(rowsInTimeZone).mockClear();
    vi.mocked(sortedOrder).mockClear();

    await search.fill("ad");
    await expect.poll(ids).toEqual(["2", "4"]);

    expect(rowsInTimeZone).not.toHaveBeenCalled();
    expect(sortedOrder).not.toHaveBeenCalled();
  });

  it("are sorted by the column clicked, then the other way, then as they came", async () => {
    const { header, ids } = await show();
    const button = header(1).getByRole("button");

    await button.click();
    await expect.poll(ids).toEqual(["2", "1", "4", "3"]);
    await expect.element(header(1)).toHaveAttribute("aria-sort", "ascending");
    // The other column of the same name is not the one sorted.
    await expect.element(header(0)).not.toHaveAttribute("aria-sort");

    await button.click();
    await expect.poll(ids).toEqual(["4", "1", "2", "3"]);
    await expect.element(header(1)).toHaveAttribute("aria-sort", "descending");

    await button.click();
    await expect.poll(ids).toEqual(["1", "2", "3", "4"]);
    await expect.element(header(1)).not.toHaveAttribute("aria-sort");
  });

  it("are narrowed to those that hold what is typed, and marked where they do", async () => {
    const { screen, grid, search, header, ids } = await show();

    await search.fill("AD");
    await expect.poll(ids).toEqual(["2", "4"]);
    await expect.element(screen.getByText("2 of 4 rows")).toBeVisible();
    expect(
      [...grid.element().querySelectorAll("[data-found]")].map((cell) => cell.textContent),
    ).toEqual(["Ada", "Adele"]);

    // Sorted as well as searched.
    await header(0).getByRole("button").click();
    await header(0).getByRole("button").click();
    await expect.poll(ids).toEqual(["4", "2"]);

    await search.click();
    await userEvent.keyboard("{Escape}");
    await expect.poll(ids).toEqual(["4", "3", "2", "1"]);
    await expect.element(grid).toHaveFocus();
  });

  it("are searched from the grid with ⌘F, and moved through again after Enter", async () => {
    const { screen, search, ids, selected } = await show();

    await screen.getByText("Grace").click();
    await userEvent.keyboard("{Meta>}f{/Meta}");
    await expect.element(search).toHaveFocus();
    await userEvent.keyboard("ad");
    await expect.poll(ids).toEqual(["2", "4"]);

    // The place Grace was selected at holds someone else now.
    expect(selected()).toEqual([]);
    await userEvent.keyboard("{Enter}{ArrowDown}");
    expect(selected()).toEqual(["2"]);
    await userEvent.keyboard("{ArrowDown}");
    expect(selected()).toEqual(["4"]);
  });

  it("are gone to the end of by ⌘↓ with nothing selected", async () => {
    const { search, ids, selected } = await show();

    await search.fill("ad");
    await expect.poll(ids).toEqual(["2", "4"]);
    await search.click();
    await userEvent.keyboard("{Enter}{Meta>}{ArrowDown}{/Meta}");
    expect(selected()).toEqual(["4"]);
  });

  it("stay searched from the field after the Enter that ends a composition", async () => {
    const { search } = await show();
    await search.click();

    // As WebKit sends it: no longer composing, but with the input method's code.
    search
      .element()
      .dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true }));
    await expect.element(search).toHaveFocus();
  });

  it("leave ⌃⌘F to the menu, which goes full screen", async () => {
    const { grid } = await show();
    const key = new KeyboardEvent("keydown", {
      key: "f",
      metaKey: true,
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    });

    grid.element().dispatchEvent(key);
    expect(key.defaultPrevented).toBe(false);
  });

  it("are copied and saved as they are shown", async () => {
    const ipc = stubIpc({ save_text_file: "result.csv" });
    const written = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    try {
      const { screen, search, header, ids } = await show();
      await search.fill("ad");
      await header(1).getByRole("button").click();
      await header(1).getByRole("button").click();
      await expect.poll(ids).toEqual(["4", "2"]);

      await screen.getByText("Adele").click();
      await userEvent.keyboard("{Meta>}a{/Meta}{Meta>}c{/Meta}");
      expect(written).toHaveBeenCalledWith("4\t100\tAdele\n2\t9.5\tAda");

      await screen.getByText("Adele").click({ button: "right" });
      await screen.getByRole("menuitem", { name: "Save all as CSV…" }).click();
      await expect
        .poll(() => ipc.sent("save_text_file")?.contents)
        .toBe("id,id,customer\n4,100,Adele\n2,9.5,Ada");
      await expect
        .element(screen.getByText("Saved 2 rows to result.csv — only those the search finds."))
        .toBeVisible();
    } finally {
      written.mockRestore();
    }
  });

  it("keep their columns' widths, and start from the top in another order", async () => {
    const { grid, search, header, ids } = await show({
      ...orders,
      rows: Array.from({ length: 500 }, (_, at) => [
        at + 1,
        String(at),
        at === 0 ? "a name much longer than any other here" : `row ${at + 1}`,
      ]),
    });
    const width = () => header(2).element().getBoundingClientRect().width;
    const before = width();

    grid.element().scrollTop = 5000;
    await expect.poll(() => ids()[0]).not.toBe("1");
    await search.fill("row");
    await expect.poll(() => ids()[0]).toBe("2");
    expect(grid.element().scrollTop).toBe(0);
    expect(width()).toBe(before);
  });
});

describe("the rows an agent marked", () => {
  const many: QueryResult = {
    columns: [{ name: "id", type_name: "INT4", instant: false }],
    rows: Array.from({ length: 300 }, (_, at) => [at + 1]),
    truncated: false,
    elapsed_ms: 1,
  };

  async function marked() {
    const screen = await renderApp(
      <div style={{ height: 300, width: 500 }}>
        <StatementRows
          result={many}
          connectionId="c1"
          statement="SELECT id"
          marks={[{ rows: [249, 250], note: "Paid twice" }]}
        />
      </div>,
    );
    const rows = () =>
      [...screen.getByRole("grid").element().querySelectorAll('[aria-current="true"]')].map(
        (row) => row.textContent,
      );
    return { screen, rows, note: screen.getByRole("button", { name: /Paid twice/ }) };
  }

  it("are gone to from the note, again after scrolling away", async () => {
    const { screen, rows, note } = await marked();
    expect(rows()).toEqual([]);

    await note.click();
    await expect.poll(rows).toEqual(["250", "251"]);
    const cell = screen.getByRole("gridcell", { name: "250", exact: true });
    await expect.element(cell).toHaveAttribute("aria-selected", "true");

    // The selection scrolls to its row from an effect, after the cell is drawn.
    await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve)));
    screen.getByRole("grid").element().scrollTo({ top: 0 });
    await expect.poll(rows).toEqual([]);
    await note.click();
    await expect.poll(rows).toEqual(["250", "251"]);
  });

  it("stay marked in another order, and are found past a search that hides them", async () => {
    const { screen, rows, note } = await marked();
    const header = screen.getByRole("columnheader").getByRole("button");
    await header.click();
    await header.click();
    const search = screen.getByRole("searchbox", { name: "Search the rows" });
    await search.fill("17");
    await expect.element(screen.getByRole("status")).toHaveTextContent("13 of 300 rows");
    expect(rows()).toEqual([]);

    await note.click();

    await expect.element(search).toHaveValue("");
    await expect.poll(rows).toEqual(["251", "250"]);
  });
});
