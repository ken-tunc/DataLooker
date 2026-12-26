# DataLooker

A PostgreSQL and BigQuery client for macOS, built with Tauri 2, Rust and React 19.

![A query and its rows, beside the schema tree](docs/images/query.png)

| Schema diagram                                                             | Query plan                                                                   |
| -------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| ![A schema's tables joined by their foreign keys](docs/images/diagram.png) | ![An analyzed plan with each step's share of the time](docs/images/plan.png) |

## Features

- **SQL editor** — completion, formatting, vim keybindings, and tabs that survive a
  restart. PostgreSQL syntax errors are marked as you type; BigQuery shows what a
  statement would scan and cost before you run it.
- **Results** — sort and search the rows without running the query again, copy a range
  as Markdown or JSON, and save them as CSV or JSON.
- **Tables** — filter, sort and page through rows. On PostgreSQL, edit them in place and
  follow foreign keys in both directions; on BigQuery, read a table as it was earlier.
- **Schema** — browse tables, routines, sequences and types, and draw a PostgreSQL schema
  as a diagram to copy as Mermaid or save as SVG. Hide tables by pattern, such as
  `*_YYYYMMDD` for those named after a day.
- **Plans** — see a PostgreSQL plan as a tree or a graph, with slow steps and bad estimates
  pointed out. Analyzing a statement never keeps what it wrote.
- **Safety** — a `DROP`, a `TRUNCATE`, or a PostgreSQL `UPDATE` or `DELETE` without a
  `WHERE` asks before it runs, and on a connection marked production every statement you
  run that writes does.
- **History and templates** — reopen any statement you ran, or keep one with `@name`
  blanks to fill in.
- **Connections** — passwords stay in the macOS keychain, BigQuery uses your `gcloud`
  sign-in, and an SSH tunnel or other command can run alongside a connection. An agent that
  needs the command starts it, except on a connection marked production.
- **Agents** — an optional local MCP server lets your AI agents read schemas, run read-only
  statements and use your templates on the connections you open to them. Share the cells you
  selected to ask about them, and an agent can open rows in a tab with the ones that matter
  marked. Notes on tables tell them what a schema does not say; an agent can suggest one, and
  you decide whether it is kept. Anything that writes is handed to you to run.
  Keep single columns from them in the schema tree, and cap what they may scan on BigQuery in
  a day.
- **Trying a change** — run a PostgreSQL `INSERT`, `UPDATE` or `DELETE` of yours or an
  agent's and roll it back, to see each row before and after and what its triggers and
  foreign keys would touch.

## Keyboard

Press ⌘? for this list in the app.

<details>
<summary>All shortcuts</summary>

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

</details>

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

- macOS, or Linux for all but the keychain and the bundle (see below)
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

On Linux, install what the `rust` job in `.github/workflows/ci.yml` does. A debug build
keeps passwords in memory until it exits, there being no keychain, and a release build
refuses to start. Without a display, `xvfb-run vp run tauri dev` opens the window.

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
../scripts/verify.sh                  # proofs, with a Verus it fetches
```

Where Playwright's own Chromium cannot be downloaded, `DATALOOKER_TEST_CHROMIUM` names
another for the browser tests.

Tests that need a PostgreSQL skip themselves when none is listening. The BigQuery ones
need a real project, reached with your Application Default Credentials, and skip unless
one is named:

```sh
DATALOOKER_TEST_BQ_PROJECT=my-project cargo test bigquery
```

`DATALOOKER_TEST_BQ_CREDENTIALS=gcloud` reaches it as gcloud's active account instead, or
as `DATALOOKER_TEST_BQ_ACCOUNT` when that is set.

`--coverage` (frontend) and `cargo llvm-cov` (backend) report coverage. What a test would
not notice, though it runs the line, is found by breaking the lines a branch changed:

```sh
cargo install --locked cargo-mutants  # once, for the backend
scripts/mutants.sh frontend
scripts/mutants.sh backend            # minutes to build, then seconds a change
```

Each change no test noticed is listed, and CI lists them in a pull request's job summary.
`vp exec stryker run` breaks the whole frontend.

A property test draws its values at random. To draw more than a run of the tests does, set
`PROPTEST_CASES=20000` for `cargo test`.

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
