//! `pabrica api <method> [json]`. Owned by stream S9.

use std::io::{Read, Write};

use pabrica_core::{Command, ErrorCode};

use crate::{API_DOCS, ApiClient, ApiError, Response, default_socket, method_help, method_table};

/// Arguments of the `api` subcommand, parsed by `src/main.rs`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApiArgs {
    pub method: Option<String>,
    /// JSON params, or `-` to read them from stdin.
    pub params: Option<String>,
    pub list: bool,
    pub pretty: bool,
}

/// Exit codes of `pabrica api`.
pub const EXIT_OK: i32 = 0;
pub const EXIT_API_ERROR: i32 = 1;
pub const EXIT_NOT_RUNNING: i32 = 2;

const USAGE: &str = "usage: pabrica api <method> [json|-] [--pretty]
       pabrica api --list | docs | help <method> | subscribe [topic,topic...]";

/// Runs one API call against the default socket and returns the exit code:
/// 0 ok, 1 API or usage error, 2 app not running.
pub fn run_cli(args: ApiArgs) -> i32 {
    run_cli_on(
        args,
        &default_socket(),
        &mut std::io::stdin().lock(),
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    )
}

/// [`run_cli`] with the socket and streams passed in, for tests.
pub fn run_cli_on(
    args: ApiArgs,
    socket: &str,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    // Output to a closed pipe is not worth reporting.
    let say = |w: &mut dyn Write, s: &str| {
        let _ = writeln!(w, "{s}");
    };
    if args.list {
        for m in method_table() {
            let rw = if m.writes { "write" } else { "read " };
            say(out, &format!("{:<24} {rw}  {}", m.name, m.help));
        }
        return EXIT_OK;
    }
    let Some(method) = args.method else {
        say(err, USAGE);
        return EXIT_API_ERROR;
    };
    match method.as_str() {
        "docs" => {
            say(out, API_DOCS);
            return EXIT_OK;
        }
        "help" => {
            return match args.params.as_deref().map(method_help) {
                Some(Some(h)) => {
                    say(out, &h);
                    EXIT_OK
                }
                Some(None) => {
                    say(err, "unknown method; see `pabrica api --list`");
                    EXIT_API_ERROR
                }
                None => {
                    say(out, USAGE);
                    EXIT_OK
                }
            };
        }
        _ => {}
    }

    let (method, params) = if method == "subscribe" {
        let topics: Vec<&str> = args
            .params
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect();
        (
            "events.subscribe".to_owned(),
            serde_json::json!({ "topics": topics }),
        )
    } else {
        match read_params(args.params.as_deref(), stdin) {
            Ok(p) => (method, p),
            Err(e) => {
                print_response(out, &e, args.pretty);
                return EXIT_API_ERROR;
            }
        }
    };
    // Check locally first, so a typo fails fast even when the app is not running.
    if let Err(e) = Command::from_method(&method, params.clone()) {
        print_response(out, &Response::from_engine(0, e), args.pretty);
        return EXIT_API_ERROR;
    }

    let client = match ApiClient::connect(socket) {
        Ok(c) => c,
        Err(ApiError::NotRunning(_)) => {
            say(
                err,
                &format!(
                    "pabrica is not running: nothing listens on {socket}. Start it with `pabrica`."
                ),
            );
            return EXIT_NOT_RUNNING;
        }
        Err(e) => {
            say(err, &format!("could not connect to {socket}: {e}"));
            return EXIT_NOT_RUNNING;
        }
    };

    if method == "events.subscribe" {
        return match client.stream(&method, params) {
            Ok(events) => {
                for ev in events {
                    if writeln!(out, "{}", to_json(&ev, args.pretty)).is_err()
                        || out.flush().is_err()
                    {
                        break;
                    }
                }
                EXIT_OK
            }
            Err(e) => report(out, err, e, args.pretty),
        };
    }

    let mut client = client;
    match client.request(&method, params) {
        Ok(r) => {
            let code = if r.ok { EXIT_OK } else { EXIT_API_ERROR };
            print_response(out, &r, args.pretty);
            code
        }
        Err(e) => report(out, err, e, args.pretty),
    }
}

fn read_params(raw: Option<&str>, stdin: &mut dyn Read) -> Result<serde_json::Value, Response> {
    let raw = match raw {
        Some("-") => {
            let mut s = String::new();
            stdin.read_to_string(&mut s).map_err(|e| {
                Response::err(
                    0,
                    ErrorCode::InvalidParams,
                    format!("Could not read stdin: {e}"),
                )
            })?;
            s
        }
        Some(s) => s.to_owned(),
        None => String::new(),
    };
    if raw.trim().is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_str(&raw).map_err(|e| {
        Response::err(
            0,
            ErrorCode::InvalidParams,
            format!("Params are not valid JSON: {e}"),
        )
    })
}

fn report(out: &mut dyn Write, err: &mut dyn Write, e: ApiError, pretty: bool) -> i32 {
    match e {
        ApiError::Remote(code, message) => {
            print_response(out, &Response::err(0, code, message), pretty);
            EXIT_API_ERROR
        }
        ApiError::Closed | ApiError::NotRunning(_) => {
            let _ = writeln!(err, "pabrica closed the connection: {e}");
            EXIT_NOT_RUNNING
        }
        e => {
            let _ = writeln!(err, "{e}");
            EXIT_API_ERROR
        }
    }
}

/// Prints `{"ok":..,"result"|"error":..}`; the request id means nothing to a shell user.
fn print_response(out: &mut dyn Write, r: &Response, pretty: bool) {
    let mut v = serde_json::json!({ "ok": r.ok });
    if let Some(res) = &r.result {
        v["result"] = res.clone();
    }
    if let Some(e) = &r.error {
        v["error"] = serde_json::to_value(e).unwrap_or_default();
    }
    let _ = writeln!(out, "{}", to_json(&v, pretty));
}

fn to_json(v: &serde_json::Value, pretty: bool) -> String {
    let s = if pretty {
        serde_json::to_string_pretty(v)
    } else {
        serde_json::to_string(v)
    };
    s.unwrap_or_default()
}
