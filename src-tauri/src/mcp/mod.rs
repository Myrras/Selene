//! In-app MCP server: lets a local AI agent read Selene's result tabs and run
//! queries over the Model Context Protocol (streamable HTTP).
//!
//! Off by default. `mcp_configure` starts it on `127.0.0.1:<port>/mcp` (loopback
//! only, never `0.0.0.0`). Every request needs `Authorization: Bearer <token>`;
//! the token lives in the OS keychain and is never logged.

pub mod claude;
mod query;
pub mod results;

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use axum::extract::{Request, State as AxumState};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use rmcp::{tool_handler, ServerHandler};
use selene_core::{CoreError, KeychainStore, Secret};
use serde::Serialize;
use tauri::{AppHandle, State};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::error::IpcError;
use results::McpTab;

/// Keychain account (under the app's service) holding the bearer token.
const TOKEN_KEY: &str = "mcp-token";

/// The current bearer token, shared with the auth middleware so a regenerate
/// takes effect on the very next request. `None` until first loaded.
type SharedToken = Arc<RwLock<Option<Secret>>>;

/// User-facing MCP settings, pushed by the frontend via `mcp_configure`.
// `enabled`/`max_rows` are read by the tools added in later slices.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct McpConfig {
    pub enabled: bool,
    pub port: u16,
    pub max_rows: u32,
    pub query_timeout_secs: u32,
}

/// Tauri managed state for the MCP server.
pub struct McpState {
    pub config: Mutex<McpConfig>,
    /// Result snapshots mirrored from the frontend (`mcp_results_sync`).
    pub results: RwLock<Vec<McpTab>>,
    token: SharedToken,
    server: tokio::sync::Mutex<ServerSlot>,
}

#[derive(Default)]
struct ServerSlot {
    running: Option<Running>,
    /// Why the last start failed (e.g. port in use).
    error: Option<String>,
}

/// A live server: its bound port and how to stop it.
pub(crate) struct Running {
    port: u16,
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

impl Running {
    async fn stop(self) {
        self.cancel.cancel();
        // Wait (bounded) so a restart on the same port finds it free.
        let mut task = self.task;
        if tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
        {
            task.abort();
        }
    }
}

impl Default for McpState {
    fn default() -> Self {
        Self {
            config: Mutex::new(McpConfig {
                enabled: false,
                port: 47821,
                max_rows: 200,
                query_timeout_secs: 120,
            }),
            results: RwLock::new(Vec::new()),
            token: SharedToken::default(),
            server: tokio::sync::Mutex::default(),
        }
    }
}

impl McpState {
    /// The bearer token, loaded from the keychain or created on first use.
    fn ensure_token(&self) -> Result<String, CoreError> {
        // One write lock across check and create, so two callers cannot both mint a token.
        let mut slot = self.token.write().expect("mcp token lock");
        if let Some(t) = slot.as_ref() {
            return Ok(t.expose().to_string());
        }
        let secret = match KeychainStore::new().get_secret(TOKEN_KEY)? {
            Some(t) => t,
            None => {
                let secret = Secret::new(new_token());
                KeychainStore::new().set_secret(TOKEN_KEY, &secret)?;
                secret
            }
        };
        let out = secret.expose().to_string();
        *slot = Some(secret);
        Ok(out)
    }

    /// Store a fresh token; the old one stops working immediately.
    fn regenerate_token(&self) -> Result<String, CoreError> {
        let token = new_token();
        let secret = Secret::new(token.clone());
        KeychainStore::new().set_secret(TOKEN_KEY, &secret)?;
        *self.token.write().expect("mcp token lock") = Some(secret);
        Ok(token)
    }
}

fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// The MCP server handler. One instance per MCP session.
#[derive(Clone)]
pub struct SeleneMcp {
    // Read by the tools added in later slices.
    pub app: AppHandle,
}

impl SeleneMcp {
    /// All tools; each slice's `#[tool_router]` block is added here.
    fn tool_router() -> ToolRouter<Self> {
        Self::results_router() + Self::query_router()
    }
}

#[tool_handler(name = "selene")]
impl ServerHandler for SeleneMcp {}

/// Bind `127.0.0.1:port` and serve MCP at `/mcp` behind bearer auth.
pub(crate) async fn serve<S, F>(
    port: u16,
    token: SharedToken,
    factory: F,
) -> std::io::Result<Running>
where
    S: ServerHandler + Send + 'static,
    F: Fn() -> S + Send + Sync + 'static,
{
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let port = listener.local_addr()?.port();
    let cancel = CancellationToken::new();
    let mcp = StreamableHttpService::new(
        move || Ok(factory()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default().with_cancellation_token(cancel.child_token()),
    );
    let router = axum::Router::new()
        .route_service("/mcp", mcp)
        .layer(middleware::from_fn_with_state(token, require_bearer));
    let stop = cancel.clone();
    let task = tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
        {
            tracing::warn!(error = %e, "MCP server stopped with an error");
        }
    });
    tracing::info!(port, "MCP server listening on 127.0.0.1");
    Ok(Running { port, cancel, task })
}

async fn require_bearer(
    AxumState(token): AxumState<SharedToken>,
    req: Request,
    next: Next,
) -> Response {
    let presented = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let ok = match (presented, token.read().expect("mcp token lock").as_ref()) {
        (Some(got), Some(want)) => ct_eq(got.as_bytes(), want.expose().as_bytes()),
        _ => false,
    };
    if !ok {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
        )
            .into_response();
    }
    next.run(req).await
}

/// Constant-time byte comparison (length is not secret: tokens are fixed-size).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    pub running: bool,
    pub port: u16,
    pub error: Option<String>,
}

fn status(slot: &ServerSlot, configured_port: u16) -> McpStatus {
    McpStatus {
        running: slot.running.is_some(),
        port: slot.running.as_ref().map_or(configured_port, |r| r.port),
        error: slot.error.clone(),
    }
}

/// Store the config and start, restart or stop the server to match it. A bind
/// failure is reported in `McpStatus.error`, not as an `IpcError`.
#[tauri::command]
pub async fn mcp_configure(
    app: AppHandle,
    state: State<'_, McpState>,
    enabled: bool,
    port: u16,
    max_rows: u32,
    query_timeout_secs: u32,
) -> Result<McpStatus, IpcError> {
    *state.config.lock().expect("mcp config lock") = McpConfig {
        enabled,
        port,
        max_rows,
        query_timeout_secs: query_timeout_secs.clamp(5, 3600),
    };
    if !enabled {
        state.results.write().expect("mcp results lock").clear();
    }
    let mut slot = state.server.lock().await;
    if let Some(r) = slot.running.take() {
        if enabled && r.port == port {
            slot.running = Some(r);
        } else {
            r.stop().await;
        }
    }
    slot.error = None;
    if enabled && slot.running.is_none() {
        state.ensure_token()?;
        match serve(port, state.token.clone(), move || SeleneMcp {
            app: app.clone(),
        })
        .await
        {
            Ok(r) => slot.running = Some(r),
            Err(e) => slot.error = Some(format!("could not listen on 127.0.0.1:{port}: {e}")),
        }
    }
    Ok(status(&slot, port))
}

#[tauri::command]
pub async fn mcp_status(state: State<'_, McpState>) -> Result<McpStatus, IpcError> {
    let port = state.config.lock().expect("mcp config lock").port;
    Ok(status(&*state.server.lock().await, port))
}

#[tauri::command]
pub async fn mcp_token_get(state: State<'_, McpState>) -> Result<String, IpcError> {
    Ok(state.ensure_token()?)
}

#[tauri::command]
pub async fn mcp_token_regenerate(state: State<'_, McpState>) -> Result<String, IpcError> {
    Ok(state.regenerate_token()?)
}

#[tauri::command]
pub async fn mcp_results_sync(
    state: State<'_, McpState>,
    tabs: Vec<McpTab>,
) -> Result<(), IpcError> {
    *state.results.write().expect("mcp results lock") = tabs;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct Dummy;
    impl ServerHandler for Dummy {}

    /// POST an MCP `initialize` and return the HTTP status code.
    async fn post_initialize(port: u16, auth: Option<&str>) -> u16 {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#;
        let auth = auth.map_or(String::new(), |a| format!("Authorization: {a}\r\n"));
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
             Accept: application/json, text/event-stream\r\n{auth}Content-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
        let mut s = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = [0u8; 12];
        s.read_exact(&mut buf).await.unwrap();
        // "HTTP/1.1 200"
        std::str::from_utf8(&buf[9..12]).unwrap().parse().unwrap()
    }

    #[tokio::test]
    async fn bearer_auth_guards_mcp_endpoint() {
        let token: SharedToken = Arc::new(RwLock::new(Some(Secret::new("right-token"))));
        let running = serve(0, token.clone(), || Dummy).await.unwrap();
        let port = running.port;

        assert_eq!(post_initialize(port, None).await, 401);
        assert_eq!(post_initialize(port, Some("Bearer wrong-token")).await, 401);
        assert_eq!(post_initialize(port, Some("right-token")).await, 401);
        assert_eq!(post_initialize(port, Some("Bearer right-token")).await, 200);

        // Regenerating swaps the shared token: the old one is refused at once.
        *token.write().unwrap() = Some(Secret::new("new-token"));
        assert_eq!(post_initialize(port, Some("Bearer right-token")).await, 401);

        running.stop().await;
    }

    #[test]
    fn ct_eq_compares_bytes() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
    }
}
