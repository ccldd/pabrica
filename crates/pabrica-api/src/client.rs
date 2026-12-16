//! The blocking client the CLI uses. Owned by stream S9.

use std::io::{self, BufRead, BufReader, Write};

use interprocess::local_socket::{Stream, prelude::*};

use crate::{ApiError, Response, socket::to_name};

/// One connection to the running app. Requests on it are answered in order.
pub struct ApiClient {
    conn: BufReader<Stream>,
    next_id: u64,
}

impl ApiClient {
    /// Connects to `socket`. `NotRunning` when nothing listens there.
    pub fn connect(socket: &str) -> Result<ApiClient, ApiError> {
        let conn = Stream::connect(to_name(socket)?).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                ApiError::NotRunning(socket.to_owned())
            }
            _ => ApiError::Io(e),
        })?;
        check_owner(&conn, socket)?;
        Ok(ApiClient {
            conn: BufReader::new(conn),
            next_id: 1,
        })
    }

    /// Sends one request and returns the whole response, error or not.
    pub fn request(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<Response, ApiError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut req = serde_json::json!({ "id": id, "method": method, "params": params });
        // Agent sessions say who they are, so the engine keeps them to their own task.
        if let Ok(s) = std::env::var("PABRICA_SESSION_ID")
            && !s.is_empty()
        {
            req["session"] = s.into();
        }
        if let Ok(t) = std::env::var("PABRICA_SESSION_TOKEN")
            && !t.is_empty()
        {
            req["token"] = t.into();
        }
        let mut line = serde_json::to_vec(&req)?;
        line.push(b'\n');
        self.send_raw(&line)?;
        self.read_response()
    }

    /// Sends one request and returns its `result`, or `Remote` with the error.
    pub fn call(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, ApiError> {
        into_result(self.request(method, params)?)
    }

    /// Starts a stream (`events.subscribe`) and yields each event until the app hangs up.
    pub fn stream(
        mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<impl Iterator<Item = serde_json::Value>, ApiError> {
        into_result(self.request(method, params)?)?;
        Ok(self
            .conn
            .lines()
            .map_while(Result::ok)
            .filter_map(|l| serde_json::from_str(&l).ok()))
    }

    /// Writes raw bytes; tests use it to send malformed lines.
    pub fn send_raw(&mut self, bytes: &[u8]) -> Result<(), ApiError> {
        let conn = self.conn.get_mut();
        conn.write_all(bytes)?;
        conn.flush()?;
        Ok(())
    }

    /// Reads the next response line.
    pub fn read_response(&mut self) -> Result<Response, ApiError> {
        let mut line = String::new();
        if self.conn.read_line(&mut line)? == 0 {
            return Err(ApiError::Closed);
        }
        Ok(serde_json::from_str(&line)?)
    }
}

fn into_result(r: Response) -> Result<serde_json::Value, ApiError> {
    match (r.ok, r.error) {
        (true, _) => Ok(r.result.unwrap_or_default()),
        (false, Some(e)) => Err(ApiError::Remote(e.code, e.message)),
        (false, None) => Err(ApiError::Remote(
            pabrica_core::ErrorCode::Internal,
            "error without a body".into(),
        )),
    }
}

/// For a second launch: asks a running app to come to the front. True if one answered.
pub fn focus_running_app(socket: &str) -> bool {
    ApiClient::connect(socket)
        .is_ok_and(|mut c| c.call("app.focus", serde_json::Value::Null).is_ok())
}

/// Windows: talk only to a pipe served by this user, so another user's pipe never gets a token.
#[cfg(windows)]
fn check_owner(conn: &Stream, socket: &str) -> Result<(), ApiError> {
    let pid = conn.peer_creds()?.pid().unwrap_or(0);
    if crate::winsec::runs_as_me(pid)? {
        return Ok(());
    }
    Err(ApiError::Io(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{socket} is served by another user's process; refusing to talk to it"),
    )))
}

#[cfg(not(windows))]
fn check_owner(_conn: &Stream, _socket: &str) -> Result<(), ApiError> {
    Ok(())
}
