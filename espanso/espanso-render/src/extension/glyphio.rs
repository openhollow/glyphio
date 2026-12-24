/*
 * This file is part of espanso (Glyphio fork).
 *
 * GLYPHIO DEVIATION: this extension is Glyphio-specific. It bridges the engine to the
 * Glyphio desktop app over a unix socket, or a named pipe on Windows (env `GLYPHIO_IPC_SOCKET`, exported by the app
 * when it spawns the engine sidecar), so interactive snippet kinds can use native Tauri
 * windows instead of modulo/wxWidgets (which this fork does not build):
 *
 *   * `glyphio_popup` — the app shows the snippet body in a popup window (cheatsheet).
 *     Resolves immediately to an empty string, so the typed trigger just disappears.
 *   * `glyphio_form`  — the app shows a form window, waits for the user to submit, and
 *     returns the filled body; cancelling aborts the expansion.
 *
 * Protocol: one newline-delimited JSON request, one newline-delimited JSON response:
 *   -> {"op":"popup"|"form","snippetId":"<uuid>"}
 *   <- {"ok":true,"text":"..."} | {"ok":false,"cancelled":true} | {"ok":false,"error":"..."}
 *
 * espanso is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 */

use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use thiserror::Error;

use crate::{Extension, ExtensionOutput, ExtensionResult, Params, Value};

/// Forms can sit open while the user types — allow plenty of time before giving up.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub struct GlyphioExtension {
    alias: &'static str,
    op: &'static str,
}

impl GlyphioExtension {
    pub fn new_form() -> Self {
        Self {
            alias: "glyphio_form",
            op: "form",
        }
    }

    pub fn new_popup() -> Self {
        Self {
            alias: "glyphio_popup",
            op: "popup",
        }
    }
}

impl Extension for GlyphioExtension {
    fn name(&self) -> &str {
        self.alias
    }

    fn calculate(
        &self,
        _: &crate::Context,
        _: &crate::Scope,
        params: &Params,
    ) -> crate::ExtensionResult {
        let Some(Value::String(snippet_id)) = params.get("snippet_id") else {
            return ExtensionResult::Error(GlyphioExtensionError::MissingSnippetId.into());
        };

        match request(self.op, snippet_id) {
            Ok(Response::Text(text)) => ExtensionResult::Success(ExtensionOutput::Single(text)),
            Ok(Response::Cancelled) => ExtensionResult::Aborted,
            Err(err) => ExtensionResult::Error(err),
        }
    }
}

enum Response {
    Text(String),
    Cancelled,
}

fn request(op: &str, snippet_id: &str) -> anyhow::Result<Response> {
    let socket_path = std::env::var("GLYPHIO_IPC_SOCKET")
        .map_err(|_| GlyphioExtensionError::SocketNotConfigured)?;

    let mut req = serde_json::json!({ "op": op, "snippetId": snippet_id }).to_string();
    req.push('\n');
    let line = exchange(&socket_path, &req)?;
    let resp: serde_json::Value = serde_json::from_str(line.trim())
        .map_err(|e| GlyphioExtensionError::BadResponse(e.to_string()))?;

    if resp.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        let text = resp
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        Ok(Response::Text(text))
    } else if resp.get("cancelled").and_then(|v| v.as_bool()) == Some(true) {
        Ok(Response::Cancelled)
    } else {
        let msg = resp
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown error")
            .to_string();
        Err(GlyphioExtensionError::AppError(msg).into())
    }
}

/// Send one request line and read one response line.
#[cfg(unix)]
fn exchange(address: &str, request: &str) -> anyhow::Result<String> {
    let mut stream = std::os::unix::net::UnixStream::connect(address)
        .map_err(|e| GlyphioExtensionError::ConnectFailed(e.to_string()))?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    stream.set_read_timeout(Some(RESPONSE_TIMEOUT))?;
    talk(&mut stream, request)
}

/// Pipes have no timeouts, so the exchange runs on a thread that is given up on instead.
#[cfg(windows)]
fn exchange(address: &str, request: &str) -> anyhow::Result<String> {
    let mut pipe = open_pipe(address)?;
    let request = request.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(talk(&mut pipe, &request));
    });
    rx.recv_timeout(RESPONSE_TIMEOUT)
        .map_err(|_| GlyphioExtensionError::BadResponse("no answer in time".into()))?
}

/// A pipe is busy for the moment between one client connecting and the next instance opening.
#[cfg(windows)]
fn open_pipe(address: &str) -> anyhow::Result<std::fs::File> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let deadline = std::time::Instant::now() + CONNECT_TIMEOUT;
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(address)
        {
            Ok(pipe) => return Ok(pipe),
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY)
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(GlyphioExtensionError::ConnectFailed(e.to_string()).into()),
        }
    }
}

fn talk<S: std::io::Read + Write>(stream: &mut S, request: &str) -> anyhow::Result<String> {
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    Ok(line)
}

#[derive(Error, Debug)]
pub enum GlyphioExtensionError {
    #[error("missing 'snippet_id' parameter")]
    MissingSnippetId,
    #[error("GLYPHIO_IPC_SOCKET is not set — is the engine running outside the Glyphio app?")]
    SocketNotConfigured,
    #[error("could not reach the Glyphio app: {0}")]
    ConnectFailed(String),
    #[error("malformed response from the Glyphio app: {0}")]
    BadResponse(String),
    #[error("{0}")]
    AppError(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever carries it, the exchange is one line each way.
    #[test]
    fn one_line_out_and_one_line_back() {
        struct Peer {
            sent: Vec<u8>,
            reply: std::io::Cursor<Vec<u8>>,
        }
        impl std::io::Read for Peer {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.reply.read(buf)
            }
        }
        impl Write for Peer {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.sent.write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut peer = Peer {
            sent: Vec::new(),
            reply: std::io::Cursor::new(b"{\"ok\":true}\nmore".to_vec()),
        };
        assert_eq!(talk(&mut peer, "hello\n").unwrap(), "{\"ok\":true}\n");
        assert_eq!(peer.sent, b"hello\n");
    }
}
