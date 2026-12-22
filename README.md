# DataLooker

A GUI database client for macOS, built with Tauri 2, Rust and React 19. It speaks
PostgreSQL and BigQuery.

## Features

- **Connections** — PostgreSQL and BigQuery, signed in as the account `bq` uses
  (`gcloud auth login`) or with Application Default Credentials (`gcloud auth
  application-default login`). Passwords stay in the macOS keychain. A
  connection can carry a shell command, such as an SSH tunnel, started and stopped from
  its header, or run only while the connection is selected.
- **SQL editor** — Monaco with tabs, which each connection reopens after a restart with
  what was written in them, completion from the database (`sqls` for PostgreSQL,
  a GoogleSQL helper for BigQuery), PostgreSQL syntax errors marked as you type,
  formatting in either dialect that keeps comments and keyword case, and vim keybindings.
  A BigQuery statement is dry-run as you type, and the footer says what it would scan,
  what that costs at on-demand pricing, which partitioned table it reads whole, or what
  BigQuery refused it for.
  A PostgreSQL connection keeps one session, so `BEGIN`, `SET` and temporary tables last
  between statements; its header says when a transaction is open, or has failed, and
  commits or rolls it back.
  ⌘Enter runs the selection, or on PostgreSQL the statement under the cursor, told
  apart by PostgreSQL's own grammar; BigQuery runs the whole text as one script.
  Several statements run in order and stop at the first that fails, each with its
  result.
  A `DROP`, a `TRUNCATE`, an `ALTER TABLE ... DROP COLUMN` and, on PostgreSQL, an `UPDATE`
  or `DELETE` without a `WHERE` ask before they run: PostgreSQL's from its parse tree,
  BigQuery's from a dry run. On a connection marked production, drawn in red, every
  statement that writes asks.
- **Results** — a virtualized grid with resizable columns, and the whole of a value the
  cell cuts short on hover, with documents indented. A range of cells, dragged or
  stretched with ⇧, is copied as a spreadsheet pastes it, or from the right-click menu
  with its headers, as Markdown, as JSON, or, from a PostgreSQL table, as an `INSERT`.
  A query's rows are sorted by a click on a column and searched as you type without
  running it again. The rows the grid shows can be saved as CSV or JSON. Points in time
  (`timestamptz`, BigQuery's `TIMESTAMP`) are shown in the connection's time zone, UTC
  unless it names another.
- **Plans** — a PostgreSQL statement's plan as a tree, estimated, or analyzed: run
  inside a read-only transaction and rolled back, so the server refuses a write and
  nothing the run did is kept, not even the table an analyzed `CREATE TABLE AS` makes,
  while a transaction you have open stays as it was. An analyzed plan shows each node's
  own share of the time, estimates tenfold or more off, and what the plan states
  outright: a sort or hash on disk, a lossy bitmap, missing workers, a filter that throws
  most rows away. Every key of a node is a click away. The plan can also be drawn as a
  graph, each line as wide as the rows it carries.
- **Schema tree** — schemas and their tables, with a folder each for functions and
  procedures (BigQuery's routines), sequences with their value and owning column, and
  types: an enum's labels, a composite's attributes, what a domain narrows. An open
  table lists its columns and, with their size, its indexes. A comment (a BigQuery
  description) is shown beside a column, and beside a table when the pointer rests on
  its name. Everything is filterable by name, and day-named tables such as
  `events_20250101` are folded into one row. Opening a routine shows the statement that
  would make it, which can be copied into a query tab to edit.
- **Diagrams** — a PostgreSQL schema's tables drawn with the foreign keys that join them,
  those of other schemas they reach included, from the button beside the schema in the
  tree. It can be narrowed to the key columns or to the tables that are joined, copied as
  Mermaid and saved as SVG; a table's name opens the table.
- **Tables** — rows with filter, sort and paging; the filter completes the table's columns
  and SQL keywords. A PostgreSQL table also shows the
  `CREATE` statement with its comments, indexes and triggers, and one with a primary key
  can be edited in place. PostgreSQL's foreign keys are followed both ways: from a cell to
  the row it references, and from a row's right-click menu to the rows that reference it.
  A BigQuery table can be read as it was at any point in its
  time-travel window, after showing what the query would scan.
- **History** — every statement run is logged and can be reopened.
- **Templates** — statements kept under a name, with `@name` blanks. Using one asks for
  each value, as text, a number, a boolean, `NULL` or SQL written as it is, and opens the
  statement it makes in a new tab.
- **Agents** — an optional MCP server on localhost, behind a token, lets your own agents
  list connections, read schemas with the keys that join their tables, run read-only
  statements, read their plans and ask what a BigQuery statement would scan. A statement that writes, they hand to you: it
  opens in a new tab, marked as theirs, and runs only if you run it. What they run or
  hand over is logged and marked.

## Keyboard

Press ⌘? for this list in the app.

| Keys              | What it does                           |
| ----------------- | -------------------------------------- |
| ⌘?                | Show these shortcuts                   |
| ⌘O                | Find a table by name and open it       |
| ⌘Y                | Reopen a query that was run before     |
| ⌘J                | Open a query template                  |
| ⌘T                | New SQL tab                            |
| ⌃Tab, ⌃⇧Tab       | Next / previous tab                    |
| Delete, Backspace | Close the focused tab                  |
| ⌘Enter            | Run the selection, or the statement    |
| ⇧⌘Enter           | Run everything in the editor           |
| ⌘E                | Show how PostgreSQL would run it       |
| ⇧⌘E               | Run it read-only and time each step    |
| ⇧⌘D, ⌘-click      | Open the table named under the cursor  |
| ⇧⌘F               | Format the statement, or the selection |
| ⌘F                | Search a query's rows                  |
| ⇧-click, ⇧↑↓←→    | Stretch the selection over a range     |
| ⌘↑↓←→             | Go to the first / last row or column   |
| ⌘A                | Select every cell                      |
| ⌘C                | Copy the selected cells                |
| Space             | Show the selected cell in full         |
| ⇧⌘D, ⌘-click      | Open the row a foreign key references  |
| ⌘Backspace        | Set the cell being edited to NULL      |
| ↑, ↓, ⌃N, ⌃P      | Next / previous node in a plan         |
| ⌃N, ⌃P            | Next / previous item in a palette      |
| ⌥↑, ⌥↓            | Move the focused connection up / down  |

## Installing a release

Download `DataLooker.app.tar.gz` from a Release, unpack it and move `DataLooker.app` to
`/Applications`. The app is self-signed, so the first launch needs **right-click → Open**
(or **System Settings → Privacy & Security → Open Anyway**).

Every merge to `main` refreshes the notes of the draft Release **DataLooker (unreleased)**.
A release is cut by running the Release workflow on `main` with the part of the version to
raise: it bumps `version` in `package.json`, builds the app, commits the bump to `main` and
publishes `v<version>`. See `.github/workflows/release.yml`.

## Development

Requirements:

- macOS (CI runs the tests on Linux)
- [Vite+](https://viteplus.dev/) — `curl -fsSL https://vite.plus | bash`. The `vp` CLI
  installs the Node.js and pnpm versions pinned in `package.json`.
- Rust, pinned in `rust-toolchain.toml`
- Tauri's [system dependencies](https://tauri.app/start/prerequisites/) — on macOS, the
  Xcode Command Line Tools
- Docker, optionally, for the demo database and the PostgreSQL-backed tests

```sh
vp install
npx skills experimental_install   # agent skills pinned in skills-lock.json
vp run tauri dev
```

### Demo database

```sh
docker compose --profile demo up -d --wait demo
```

Connect to `localhost:55433`, database `demo`, user and password `demo`.
`docker compose --profile demo down -v` removes it.

### Tests

```sh
vp exec playwright install chromium   # once, for the browser tests
vp check                              # format, lint, type check
vp test --run                         # frontend
docker compose up -d --wait           # PostgreSQL for the live tests
cd src-tauri && cargo test            # backend
```

Tests that need a PostgreSQL skip themselves when none is listening. The BigQuery ones
need a real project, reached with your Application Default Credentials, and skip unless
one is named:

```sh
DATALOOKER_TEST_BQ_PROJECT=my-project cargo test bigquery
```

`DATALOOKER_TEST_BQ_CREDENTIALS=gcloud` reaches it as gcloud's active account instead, or
as `DATALOOKER_TEST_BQ_ACCOUNT` when that is set.

`--coverage` (frontend) and `cargo llvm-cov` (backend) report coverage.

### Building the app

```sh
./scripts/make-signing-identity.sh
APPLE_SIGNING_IDENTITY="DataLooker Self-Signed" vp run tauri build
```

The bundle lands in `src-tauri/target/release/bundle/macos/`. The self-signed certificate
keeps the app's signature stable across builds, so macOS remembers the keychain access you
granted. The built app and `vp run tauri dev` share the same data directory.

## License

MIT
