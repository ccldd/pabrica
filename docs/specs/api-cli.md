# Control API and CLI

## What it does

pabrica can be driven from a shell. The running app listens on a local socket, and `pabrica api <method> [json]` sends one request and prints the JSON reply. A Claude session uses this to read and change the board, todos, themes and config. It replaces a Model Context Protocol (MCP) server, the way herdr does it.

The agents pabrica runs use the same API to report that a task is done or blocked.

## Behaviour the user sees

```
$ pabrica api board.get '{"filter":{"blocked":true}}'
{"ok":true,"result":{"rows":[...]}}

$ pabrica api row.create '{"kind":"bug","title":"Crash on empty config","repo":"pabrica"}'
{"ok":true,"result":{"id":"row_01J..."}}

$ pabrica api theme.set '{"name":"Harbour Night"}'
{"ok":true,"result":null}
```

- **`pabrica`** with no arguments opens the GUI. If one is already running, it brings that window to the front and exits.
- **`pabrica api <method> [json]`**: params come from the argument, or from stdin when the argument is `-`. Exit code 0 on success, 1 on an API error, 2 when the app is not running.
- **`pabrica api --list`** prints every method with a one-line description.
- **`pabrica api docs`** prints `docs/api.md`, which is embedded in the executable.
- **`pabrica api events.subscribe '{"topics":["board"]}'`** streams one JSON event per line until interrupted.
- **`--pretty`** indents the output.

## Transport

- **Socket**: the `interprocess` crate's local sockets. A named pipe `pabrica-<user>` on Windows, a Unix socket at `$XDG_RUNTIME_DIR/pabrica.sock` elsewhere. `PABRICA_SOCKET` overrides both.
- **Access**: the socket is only open to the current user (pipe security descriptor on Windows, mode `0600` on Unix). There is no token.
- **Framing**: one JSON object per line in each direction.

```json
{"id": 1, "method": "task.close", "params": {"id": "task_01J...", "resolution": "done"}}
{"id": 1, "ok": true, "result": null}
{"id": 2, "ok": false, "error": {"code": "not_found", "message": "No task task_01X"}}
```

## Methods

Method names are the serde names of `core::protocol::Command` variants, so the API and the UI can never drift apart.

| Group | Methods |
|---|---|
| **board** | `board.get` |
| **row** | `row.get`, `row.create`, `row.update`, `row.move`, `row.close`, `row.split` |
| **task** | `task.get`, `task.create`, `task.update`, `task.close`, `task.reopen`, `task.complete`, `task.block`, `task.reply` |
| **agent / session** | `agent.list`, `session.list`, `session.transcript`, `session.permission` |
| **artifact / decision** | `artifact.add`, `artifact.list`, `decision.add`, `decision.list` |
| **todo** | `todo.list`, `todo.create`, `todo.update`, `todo.done`, `todo.delete`, `reminder.set` |
| **search / history** | `search`, `search.remote`, `history.list` |
| **integration** | `pr.get`, `pr.refresh`, `pr.mark_ready`, `pr.merge`, `workitem.get`, `integration.status` |
| **config / theme** | `config.get`, `config.patch`, `secret.set`, `secret.status`, `theme.list`, `theme.get`, `theme.set`, `theme.save` |
| **orchestrator** | `orchestrator.status`, `orchestrator.pause`, `orchestrator.resume` |
| **app** | `app.focus`, `app.navigate`, `app.screen`, `notify`, `events.subscribe`, `version` |

- **`app.screen`** returns what is on screen now: page, selection and filter. The chat feature uses it.
- **`app.navigate`** opens a page or an entity in the GUI.
- **`pr.merge` asks you first.** A call from the socket raises a confirmation dialog in the app, because only you merge (decision D11).
- **`secret.get` does not exist.**

## Key types

```rust
// pabrica-api
pub struct ApiServer;
impl ApiServer {
    /// Accepts connections and forwards each request to the engine.
    pub async fn serve(socket: SocketName, engine: EngineHandle) -> Result<(), ApiError>;
}

pub struct ApiClient;
impl ApiClient {
    pub fn connect(socket: &SocketName) -> Result<ApiClient, ApiError>;   // blocking; used by the CLI
    pub fn call(&mut self, method: &str, params: serde_json::Value) -> Result<serde_json::Value, ApiError>;
    pub fn stream(&mut self, method: &str, params: serde_json::Value) -> impl Iterator<Item = serde_json::Value>;
}

#[derive(Serialize, Deserialize)]
pub struct Request { pub id: u64, #[serde(flatten)] pub command: Command }

#[derive(Serialize, Deserialize)]
pub struct Response { pub id: u64, pub ok: bool,
    pub result: Option<serde_json::Value>, pub error: Option<ApiErrorBody> }

/// Name and one-line help for every method, generated from the Command enum.
pub fn method_table() -> Vec<MethodInfo>;
```

## `docs/api.md`

Stream S9 writes it. It is the page a Claude session reads to learn the API. It holds: how to call, one section per method with params and an example, the theme file keys, the config keys, and recipes such as "what is blocked on me" and "add a todo with a reminder". A test fails if a `Command` variant is missing from the page.

## Acceptance criteria

1. A round-trip test starts the server with `FakeEngine` and calls it through `ApiClient` on Windows and Linux.
2. Every `Command` variant is reachable by its method name and listed by `--list`.
3. Malformed JSON, an unknown method and wrong params each return a typed error and keep the connection open.
4. `pabrica api` exits with code 2 and a clear message when no app is running.
5. A second `pabrica` launch focuses the first window.
6. `events.subscribe` streams events until the client disconnects, and a slow client never stalls the engine.
7. Another OS user cannot connect to the socket.
8. The docs coverage test passes.

## Status

Not started.
