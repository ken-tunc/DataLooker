# CLAUDE.md

DataLooker is a GUI database client for macOS: Tauri 2 (Rust) + React 19, for PostgreSQL
and BigQuery.

This file holds the decisions the code cannot show. Anything a reader gets from the code —
what a module does, which file holds what, a number the code already names — stays out, so
that nothing here goes stale when the code moves. A reason that belongs to one module goes
in that module's doc comment, not here.

## Working here

- Everything committed is in English: code, comments, docs, commit messages and pull
  requests.
- Comment why, never what: a reason, a constraint or a workaround the code cannot show.
  Leave out history ("used to", "was changed to") and anything that restates the code.
- Make a convention a check, not a paragraph: oxlint rules live in `vite.config.ts`,
  clippy lints in `src-tauri/Cargo.toml`, and a hook in `.claude/settings.json` for what
  can only be enforced at the moment a file is written.
- A component fetches what it renders; React Query's cache makes two components asking for
  the same thing one request. A parent holds only the state its children share.
- Do not hand-memoize: the React Compiler is on, and `no-restricted-imports` rejects
  `useCallback`, `useMemo` and `memo`. A component it cannot compile fails the build and the
  browser tests rather than being left out. Within one component it may keep several steps
  as one, so a costly step whose inputs change less often goes in a hook of its own.
- Tests sit inside the file they cover — a `#[cfg(test)]` module in Rust, an
  `import.meta.vitest` block in TypeScript — and nothing is exported for a test's sake.
  The exception is `*.browser.test.tsx`, which runs in a real Chromium against
  `src/test/harness.tsx`, a stand-in for Tauri's `invoke`. Use one when the behaviour
  lives in the wiring between components.
- A test that needs a server sits in a `live` module beside the code it covers. It skips
  itself only when the server is absent; a server that answers has to work.
- Code that reads or writes a language, or that has to hold for every value, has a property
  test beside its examples: proptest in Rust, fast-check in TypeScript. Judge it by
  something that is not the code again — PostgreSQL's own parser (`pg_query`), a live
  server, an inverse, a slower and plainer way to the answer. Commit the
  `proptest-regressions/` file a failure leaves.
- `scripts/mutants.sh` names the changes no test would notice on the lines a branch
  touched. It is a list to read and not a gate, since a survivor may change nothing a test
  could see: add a test where the behaviour matters, never one that repeats the code to
  raise the score.
- Validate with `vp check` and `vp test --run`, and in `src-tauri` with `cargo fmt
  --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test`; after touching
  `sql_text/`, `scripts/verify.sh` too. CI runs exactly these.
- Update `README.md` and this file in the change that makes them stale.

## Toolchain

`vp` (Vite+) is the whole TypeScript toolchain and installs the pinned Node.js and pnpm, so
do not add a version manager. `vp <name>` runs a built-in, `vp run <name>` a `package.json`
script. Its docs are in `node_modules/vite-plus/docs`. Run `vp install` after pulling.

`skills-lock.json` pins the agent skills, which are not committed: `npx skills
experimental_install` restores them. Use the daisyUI skill whenever you touch the UI.

## Architecture

`app::App` holds what DataLooker can do and knows nothing about Tauri. The window's
commands (`commands/`) and the MCP server (`mcp/`) are both thin callers of it, so an agent
and a reader can do the same set of things and no operation exists twice. What only a window
can do — saving to a file the reader picks in a dialog — is a command marked `[window]`,
which takes the window instead of `App`. The window itself is granted no file access.

Commands and events are declared once, in `commands!` and `events!` in
`commands/mod.rs`. ts-rs writes `src/bindings/` from the Rust types during `cargo test`;
never edit it by hand, and re-run the Rust tests after changing a type that crosses the
boundary — CI fails when the committed copy differs. Only `src/lib/commands.ts` and
`src/lib/events.ts` name a command or an event.

Commands fail with `AppError`, `{ kind, message }`, and the frontend branches on `kind`,
never on the message.

Drivers are an enum (`drivers::session::Session`), not a trait: the set is closed, the
compiler says when a driver was left out of an operation, and what a driver cannot do is an
arm returning `AppError::Unsupported`.

A cell crosses IPC as JSON. An integer beyond JavaScript's safe range, and a number with
more digits than a JSON number keeps, is sent as a string, because a JSON number would
arrive rounded. A point in time is sent in UTC and moved into the connection's
zone by the grid, so a result need not be read again to be seen in another.

## Proofs

What splits a statement into names, strings and comments, and what writes a value or a name
into one, is `sql_text/`, and Verus proves it: a value stays one value, and the statement
around it reads as it did. Tests cannot show that, since what breaks it is a combination
nobody thought of. So anything that quotes or skips over SQL calls this module rather than
escaping by hand.

The proof is of the code that ships, not of a model beside it that could drift, which is why
it is Verus and not Lean. The contracts are attributes behind `cfg(verus_only)`, so the app
neither builds nor depends on Verus, and rustfmt and clippy read plain Rust. In exchange the
module keeps to bytes, `std` and the loops Verus follows.

What a proof is worth is its specification: the first half of `sql_text/proof.rs` says how
the databases read SQL, and only a person can check that against them. Change it when a
database reads otherwise, never to let code pass, and use no `assume`, `admit` or
`external_body`. Verus is pinned in `scripts/verify.sh`.

## Storage

`meta.db` (SQLite via sqlx) holds the app's own data. A migration once merged is never
edited — sqlx checksums it and refuses to start — so a schema change is a new file.

Secrets live in the OS keychain behind `SecretStore`, which tests replace with an in-memory
store. They share one keychain item and are cached once read, because macOS asks per item
and asks again after every build that changes the signature. The keychain write sits
inside the SQLite transaction so a keychain failure rolls the row back.

A connection's driver settings are one JSON `config` column, so a new driver needs no
migration. Its shell command, and whether that runs only while the connection is
selected, its time zone, and whether it is marked production or open to agents, and the
tables its tree leaves out are columns of their own: they belong to the reader, not the driver.

## Sessions

A connection holds one database session for the reader, reused so that `BEGIN`, `SET` and
temporary tables survive between statements; statements on it run one at a time. The
catalog — the tree, a table's columns and definition — is read over a second session, so
it never waits behind the reader's query or fails inside their aborted transaction. The
tree therefore shows what is committed.

A cancelled statement leaves the wire mid-row, so its session is dropped; an error the
server reported leaves it usable.

Whether the reader's session is inside a transaction is asked of the server after each
statement on it and kept beside the session, so the header can say so without waiting
behind the reader's next query. sqlx reads the answer the server sends with every
statement but does not expose it.

A grid save is one transaction on the reader's session, checked against each row's `xmin`,
with values sent as text and cast to the column's type. It is refused while the reader has
a transaction open, since its `COMMIT` would end theirs. A relation with no primary key,
and every BigQuery table, is read-only: there is no key to name a row by.

## BigQuery

Every statement is a job, so there is no session; what is kept is the authenticated
client. A running job is polled until it finishes rather than timed out, and cancelling
cancels the job, since it is billed either way.

A query is billed for every column it scans whatever its `LIMIT`, so an unfiltered,
unsorted page of a table is listed rather than queried, and completion — asked on
keystrokes — reads a table's columns with `tables.get` rather than `INFORMATION_SCHEMA`.

It signs in as the reader through gcloud, so a connection stores no secret. A connection
picks one of gcloud's two sign-ins. Application Default Credentials (`gcloud auth
application-default login`) are read from their file, and only a person's are accepted.
gcloud's own account (`gcloud auth login`, the one `bq` uses) lives in gcloud's private
storage, so gcloud is asked for a token with `config-helper` and decides whom it is for,
service account included, as it does for `bq`. Either way the credentials are read again
once the token is refused or spent, so signing in again needs no restart.

The OAuth scope is not read-only: what the reader may do is their account's to decide, as
it is the role's on PostgreSQL.

## Completion

PostgreSQL is completed by `sqls`, one per connection, started by the first completion
request. It is told the connection through `initializationOptions`, never a config file,
because a file with a password outlives the process that wrote it. Rust composes only
`initialize` and otherwise forwards bytes; the client is `src/lib/lsp/client.ts`.

`sqls` reads the schema as it starts and keeps it, so one that started through another
connection's tunnel would offer that database's names long after the tunnel is gone. It is
therefore refused while a different command holds the port, even one the reader started, and
asked for again at the next completion. So is one asked for before the connection's own
command has made the database reachable, since `sqls` starts without one and never looks again.

BigQuery is completed by `bigquery-analyzer/`, a GoogleSQL helper. A language server would
need credentials of its own, so the app asks BigQuery itself and the helper only reads the
statement.

The helper is downloaded, not built (it takes hours): `analyzer/fetch.rs` pins one Release
by address and hash. `.github/workflows/analyzer.yml` publishes a Release when the helper
changes on `main` under a new version, so the pin is updated in a later change of its own,
together with the version `analyzer/mod.rs` expects. Any change under `bigquery-analyzer/`
other than Markdown — a comment included — has to raise `kVersion` in `main.cc`, or that
workflow fails.

## Agents (MCP)

The server is off until the reader opens it. Its port is stored so an agent configured once
keeps working; its token is in the keychain, because it buys the running app, which holds
the database keys.

An agent sees only the connections the reader opened to it, and a new one starts closed. A
closed connection is refused in the words of one that does not exist, so an agent cannot
learn that it is there.

An agent may only read, and that is a decision, not a stage. The database enforces it, not
a parser here: a PostgreSQL statement runs inside `BEGIN READ ONLY`, which the statement
cannot undo, and is rolled back rather than committed, since `EXPLAIN ANALYZE` carries out
`CREATE TABLE AS` without the read-only check. The reader's Explain is held the same way.
A BigQuery statement is dry-run first and runs only if BigQuery calls it a `SELECT`. An
agent has its own sessions, a row cap and a deadline, since nobody is watching to
cancel it. Its runs are logged beside the reader's and marked.

A column the reader hides from agents is taken out of the statement, not out of its result:
a name looked for in the result is lost to an alias, and a `WHERE` that guesses gives a value
away without returning it. The table is replaced, where the statement names it, by a query of
its other columns, and whatever could reach it unnamed is followed or refused. In doubt an
agent is refused, down to every statement on the connection once a hidden column is gone,
since it may only have been renamed. What the reader shares is held to the same.

A day's scan limit is counted by BigQuery's estimate, before the statement runs, and nothing is
given back: what was billed is known too late to refuse it, or never for a statement given up on.

A statement an agent may not run is handed to the reader instead: it opens in a tab and
runs, if at all, on the reader's session by the reader's hand, so read-only holds without
the reader copying between the agent and the editor.

The reader can try such a statement first (`drivers/postgres/trial.rs`): it is carried out
on their session and rolled back, rather than its rows being worked out from a `SELECT`,
because only the statement itself fires its triggers, cascades and constraints. That takes
real locks and spends sequence numbers, so it has a deadline the server enforces, the
dialog says so every time, and no agent may ask for one.

An agent runs the reader's templates by name, so a figure the reader has defined is not
guessed at again. Every template is offered, since one belongs to no connection. Filling the
blanks is Rust's alone, for the window too: what is a blank and how a value is quoted
differ by driver, and a second copy would drift. Templates are two tools rather than one tool
each, because the blanks depend on the connection.

The reader shares the cells they selected, one selection at a time and in memory only, and
an agent is told nothing else of what is on their screen. A connection closed to agents
stays closed here too: the reader is refused with the reason, since a selection made by
mistake would be out for good. The other way, an agent opens rows in a tab by naming a
statement, never by handing over rows, so what the reader judges is what the database
answered.

A note says what a table's schema does not. It is kept in `meta.db`, never as a comment in
the database, which DataLooker only reads for an agent. An agent only suggests one, and no
agent is given it before the reader keeps it: a suggestion can rest on what the data said,
and approval is what stops a row from instructing the next agent. A suggestion does not
bring the window forward; it waits to be looked at.

An agent that finds a database out of reach has the connection's command started for it,
even one that otherwise runs only while the connection is selected, but never on a
connection marked production: there the reader decides when a way in is open. Two tunnels often
forward the same local port, and whatever answers there may be another connection's
database, so an agent is refused while a different command holds the port, and the reader's
command takes the port from one an agent had started. Until it does, the reader is refused
too, since they never opened that tunnel and could write through it unaware. The same holds
for a tunnel an agent's command left behind, as `ssh -f` does, which only the reader can stop.
Whose tunnel it is is asked again once a session has connected and before anything runs on
it, because one can open between the first asking and the connecting. Marking a
connection production stops a command an agent had started for it.

## Processes

A connection's command, `go install`, and the lookup of a language server all go through
the reader's login shell (`$SHELL -l -c`), because an app opened from Finder inherits a
`PATH` without Homebrew or Go. A command that may fork is stopped by killing its process
group: what the reader wrote is rarely one process, and killing the shell alone would leave
a tunnel holding its port.

## Frontend

- A pane is never unmounted while its tab is open, nor a connection's workspace while it is
  out of front: hidden, not removed, so pending edits and results survive.
- A scroll container a child measures is held in state, not a ref: React attaches a
  parent's ref after the children's effects have run.
- Monaco is imported feature by feature (`features/sql-editor/monaco.ts`) and loads when a
  connection is first opened. It holds one theme for everything it draws, so it is set
  there once.
- daisyUI's `dark` is the only theme; nothing follows the OS.
- One density: a control is `sm` wherever the reader works — a pane, a panel, a dialog —
  and text they read there is `text-sm`. `xs` is for what sits inside a line: a tab, a
  list row, an alert, the title bar, the connection rail, the editor's status line, a
  control over a canvas.
- A button is an icon (`components/IconButton.tsx`) where the icon is one every app uses:
  run, add, edit, delete, copy, page. It keeps its words where no icon says the same —
  Explain, Try, which format is copied — and where a press settles something: a dialog's
  answers, saving or discarding edits, ending a transaction.

## Build and release

- A workflow's actions are pinned to a commit in `.github/workflows/actions.lock`, since a
  tag can be moved to other code; the runner refuses an action the lockfile does not name.
  After adding an action or changing its tag, run `gh actions-lock` (the
  `github/gh-actions-lock` extension). Never edit the lockfile by hand.
- The bundle identifier `org.kentunc.datalooker` also decides where app data lives, so
  changing it strands existing data.
- `package.json` is the only source of the version; `src-tauri/Cargo.toml` stays at
  `0.0.0`.
- A build is signed when `APPLE_SIGNING_IDENTITY` names an identity. The certificate is not
  for Gatekeeper: macOS ties keychain access to the signature, and an unsigned build's
  signature changes every build.
- The window is transparent with its own title bar, which needs `macOSPrivateApi`. Every
  panel paints its own background.
- `dragDropEnabled: false`, because Tauri's native file drop swallows HTML5 drag and drop.
- The production CSP allows no inline scripts. `style-src 'unsafe-inline'` and
  `worker-src blob:` are for Monaco, which injects styles and spawns workers.
