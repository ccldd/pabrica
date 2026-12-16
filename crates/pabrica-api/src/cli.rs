//! `pabrica api <method> [json]`. Owned by stream S9.

use std::io::Read;

use pabrica_core::Command;

use crate::method_table;

/// Arguments of the `api` subcommand, parsed by `src/main.rs`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApiArgs {
    pub method: Option<String>,
    /// JSON params, or `-` to read them from stdin.
    pub params: Option<String>,
    pub list: bool,
    pub pretty: bool,
}

/// Runs one API call and returns the exit code: 0 ok, 1 API error, 2 app not running.
pub fn run_cli(args: ApiArgs) -> i32 {
    if args.list {
        for m in method_table() {
            println!("{:<24} {}", m.name, m.help);
        }
        return 0;
    }
    let Some(method) = args.method else {
        eprintln!("usage: pabrica api <method> [json] (see --list)");
        return 1;
    };
    let raw = match args.params.as_deref() {
        Some("-") => {
            let mut s = String::new();
            if let Err(e) = std::io::stdin().read_to_string(&mut s) {
                eprintln!("could not read stdin: {e}");
                return 1;
            }
            s
        }
        Some(s) => s.to_owned(),
        None => String::new(),
    };
    let params = if raw.trim().is_empty() {
        serde_json::Value::Null
    } else {
        match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("params are not valid JSON: {e}");
                return 1;
            }
        }
    };
    if let Err(e) = Command::from_method(&method, params) {
        eprintln!("{e}");
        return 1;
    }
    // TODO(S9): connect over the local socket and print the reply.
    eprintln!("pabrica is not running (the API server is not built yet)");
    2
}
