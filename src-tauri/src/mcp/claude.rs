//! One-click `claude mcp add` for the in-app MCP server.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tauri::State;
use tokio::process::Command;

use super::McpState;
use crate::error::IpcError;

const NOT_FOUND: &str = "Claude Code CLI not found; use Copy command instead";
const TIMEOUT: Duration = Duration::from_secs(20);

/// Well-known install locations of the `claude` CLI, for when the GUI app's
/// minimal PATH hides it.
fn candidate_paths(home: Option<&str>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = home {
        let h = PathBuf::from(h);
        v.push(h.join(".local/bin/claude"));
        v.push(h.join(".claude/local/claude"));
    }
    v.push(PathBuf::from("/opt/homebrew/bin/claude"));
    v.push(PathBuf::from("/usr/local/bin/claude"));
    v
}

/// First line of a finder command's stdout, if it succeeded.
async fn first_line(mut cmd: Command) -> Option<PathBuf> {
    let out = tokio::time::timeout(TIMEOUT, cmd.stdin(Stdio::null()).output())
        .await
        .ok()?
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    let line = s.lines().next()?.trim();
    (out.status.success() && !line.is_empty()).then(|| PathBuf::from(line))
}

async fn find_claude() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let mut c = Command::new(shell);
        c.args(["-lc", "command -v claude"]);
        if let Some(p) = first_line(c).await {
            return Some(p);
        }
    }
    #[cfg(windows)]
    {
        let mut c = Command::new("where");
        c.arg("claude");
        if let Some(p) = first_line(c).await {
            return Some(p);
        }
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok();
    candidate_paths(home.as_deref())
        .into_iter()
        .find(|p| p.is_file())
}

/// Replace the token wherever the CLI echoes it back.
fn redact(s: &str, token: &str) -> String {
    s.replace(token, "<token>")
}

async fn run(claude: &PathBuf, args: &[&str]) -> Result<std::process::Output, IpcError> {
    let mut cmd = Command::new(claude);
    cmd.args(args).stdin(Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(TIMEOUT, cmd.output()).await {
        Ok(Ok(o)) => Ok(o),
        Ok(Err(e)) => Err(IpcError::new("mcp", format!("could not run claude: {e}"))),
        Err(_) => Err(IpcError::new("mcp", "claude timed out")),
    }
}

/// Register Selene's MCP server with Claude Code (user scope), replacing any
/// earlier `selene` entry so the port and token stay current.
#[tauri::command]
pub async fn mcp_install_claude(state: State<'_, McpState>) -> Result<String, IpcError> {
    let port = state.config.lock().expect("mcp config lock").port;
    let token = state.ensure_token()?;
    let claude = find_claude()
        .await
        .ok_or_else(|| IpcError::new("mcp", NOT_FOUND))?;

    // Failure is expected when no entry exists yet.
    let _ = run(&claude, &["mcp", "remove", "selene", "-s", "user"]).await;
    let url = format!("http://127.0.0.1:{port}/mcp");
    let header = format!("Authorization: Bearer {token}");
    let out = run(
        &claude,
        &[
            "mcp",
            "add",
            "--transport",
            "http",
            "-s",
            "user",
            "selene",
            &url,
            "--header",
            &header,
        ],
    )
    .await?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(IpcError::new("mcp", redact(err.trim(), &token)));
    }
    Ok("Added to Claude Code".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_include_home_and_system_paths() {
        let v = candidate_paths(Some("/home/u"));
        assert_eq!(v[0], PathBuf::from("/home/u/.local/bin/claude"));
        assert_eq!(v[1], PathBuf::from("/home/u/.claude/local/claude"));
        assert!(v.contains(&PathBuf::from("/opt/homebrew/bin/claude")));
        assert!(v.contains(&PathBuf::from("/usr/local/bin/claude")));
        assert_eq!(candidate_paths(None).len(), 2);
    }

    #[test]
    fn redact_hides_token() {
        assert_eq!(
            redact("bad Bearer abc123 x", "abc123"),
            "bad Bearer <token> x"
        );
    }
}
