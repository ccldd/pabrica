//! JSON-lines framing: one request or response object per line. Owned by stream S9.

use pabrica_core::{Command, EngineError, ErrorCode};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub command: Command,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiErrorBody>,
}

impl Response {
    pub fn ok(id: u64, result: serde_json::Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(ApiErrorBody {
                code,
                message: message.into(),
            }),
        }
    }

    pub fn from_engine(id: u64, e: EngineError) -> Self {
        Self::err(id, e.code, e.message)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("pabrica is not running (nothing listens on {0})")]
    NotRunning(String),
    #[error("pabrica is already running (something listens on {0})")]
    AlreadyRunning(String),
    #[error("{0:?}: {1}")]
    Remote(ErrorCode, String),
    #[error("the app closed the connection")]
    Closed,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("bad json: {0}")]
    Json(#[from] serde_json::Error),
}

/// Parses one request line. A bad line still yields a response, so the connection stays open.
/// The `session` a request names: the agent session the CLI runs in (`PABRICA_SESSION_ID`).
pub fn request_session(line: &str) -> Option<pabrica_core::SessionId> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let s = v.get("session")?.as_str()?;
    (!s.is_empty()).then(|| s.into())
}

/// The `token` a request sends: the secret the engine gave its agent session (`PABRICA_SESSION_TOKEN`).
pub fn request_token(line: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let t = v.get("token")?.as_str()?;
    (!t.is_empty()).then(|| t.to_owned())
}

pub fn parse_request(line: &str) -> Result<(u64, Command), Response> {
    let v: serde_json::Value = serde_json::from_str(line)
        .map_err(|e| Response::err(0, ErrorCode::InvalidParams, format!("Malformed JSON: {e}")))?;
    let id = v.get("id").and_then(serde_json::Value::as_u64).unwrap_or(0);
    let Some(method) = v.get("method").and_then(serde_json::Value::as_str) else {
        return Err(Response::err(
            id,
            ErrorCode::InvalidParams,
            "A request needs a \"method\" string",
        ));
    };
    let params = v.get("params").cloned().unwrap_or_default();
    Command::from_method(method, params)
        .map(|c| (id, c))
        .map_err(|e| Response::from_engine(id, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_may_name_its_agent_session() {
        let line = r#"{"id":1,"method":"version","session":"ses_1"}"#;
        assert_eq!(request_session(line), Some("ses_1".into()));
        assert_eq!(request_session(r#"{"id":1,"method":"version"}"#), None);
        assert!(parse_request(line).is_ok());
    }

    #[test]
    fn parses_and_rejects_with_typed_errors() {
        let (id, cmd) = parse_request(r#"{"id":7,"method":"version"}"#).unwrap();
        assert_eq!((id, cmd), (7, Command::Version));

        let e = parse_request("{nope").unwrap_err();
        assert_eq!(e.error.unwrap().code, ErrorCode::InvalidParams);

        let e = parse_request(r#"{"id":3,"method":"no.such"}"#).unwrap_err();
        assert_eq!(e.id, 3);
        assert_eq!(e.error.unwrap().code, ErrorCode::UnknownMethod);

        let e = parse_request(r#"{"id":4,"method":"row.get","params":{"x":1}}"#).unwrap_err();
        assert_eq!(e.error.unwrap().code, ErrorCode::InvalidParams);
    }

    #[test]
    fn ok_null_result_is_written_out() {
        let s = serde_json::to_string(&Response::ok(1, serde_json::Value::Null)).unwrap();
        assert_eq!(s, r#"{"id":1,"ok":true,"result":null}"#);
    }
}
