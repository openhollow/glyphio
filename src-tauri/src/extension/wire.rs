//! The messages between the browser extension and the app.
//!
//! Browsers fix the framing: a 32-bit length in the machine's byte order, then that many bytes of
//! JSON. The relay passes the same frames on over the local socket, so both hops read alike.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt};

/// The most a browser will send in one message.
pub const LARGEST: usize = 64 * 1024 * 1024;

/// From the extension.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FromBrowser {
    Hello {
        #[serde(default)]
        version: String,
        /// Start the app if it isn't running. Read by the relay.
        #[serde(default)]
        start: bool,
    },
    Begin {
        id: String,
        mode: String,
        /// `true` for straight to the clipboard; absent for however the app is set up.
        #[serde(default)]
        silent: Option<bool>,
        #[serde(default)]
        title: String,
        #[serde(default)]
        url: String,
    },
    /// The next rows of the picture, as a base64 PNG.
    Part { id: String, png: String },
    Progress { id: String, fraction: f64 },
    End {
        id: String,
        scale: f64,
        #[serde(default)]
        reason: String,
    },
    Cancel { id: String, message: String },
    /// Photograph the whole browser window, which only the app can do.
    Window {
        id: String,
        #[serde(default)]
        silent: Option<bool>,
    },
}

/// To the extension.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ToBrowser {
    Ready { version: String, max_height: u32 },
    /// From the relay: the app isn't running and nobody asked for it to be started.
    Absent,
    Done { id: String },
    Error { id: String, message: String },
    Request { id: String, mode: String },
    Stop { id: String },
}

/// The relay's introduction to the app, ahead of anything the extension says.
#[derive(Debug, Deserialize, Serialize)]
pub struct Introduction {
    /// The browser's process id, which is how the app knows whose window is in front.
    pub browser: Option<u32>,
}

/// The next frame, or `None` at the end of the stream.
pub fn read_frame(from: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match from.read_exact(&mut len) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    let mut body = vec![0; checked_len(len)?];
    from.read_exact(&mut body)?;
    Ok(Some(body))
}

/// [`read_frame`] on an async stream.
pub async fn next_frame(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match from.read_exact(&mut len).await {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    };
    let mut body = vec![0; checked_len(len)?];
    from.read_exact(&mut body).await?;
    Ok(Some(body))
}

fn checked_len(len: [u8; 4]) -> io::Result<usize> {
    let len = u32::from_ne_bytes(len) as usize;
    if len > LARGEST {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("a {len}-byte message is too large")));
    }
    Ok(len)
}

pub fn frame(message: &impl Serialize) -> Vec<u8> {
    let body = serde_json::to_vec(message).expect("messages are plain data");
    let mut out = (body.len() as u32).to_ne_bytes().to_vec();
    out.extend(body);
    out
}

pub fn write_frame(to: &mut impl Write, body: &[u8]) -> io::Result<()> {
    to.write_all(&(body.len() as u32).to_ne_bytes())?;
    to.write_all(body)?;
    to.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_the_trip_and_the_stream_ends_cleanly() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, b"{\"a\":1}").unwrap();
        bytes.extend(frame(&ToBrowser::Stop { id: "x".into() }));
        let mut from = bytes.as_slice();
        assert_eq!(read_frame(&mut from).unwrap().unwrap(), b"{\"a\":1}");
        assert_eq!(read_frame(&mut from).unwrap().unwrap(), br#"{"type":"stop","id":"x"}"#);
        assert!(read_frame(&mut from).unwrap().is_none());
    }

    #[test]
    fn an_absurd_length_is_refused_before_any_memory_is_taken() {
        assert!(read_frame(&mut [0xff, 0xff, 0xff, 0xff].as_slice()).is_err());
    }

    #[test]
    fn messages_read_as_the_extension_writes_them() {
        let m = r#"{"type":"begin","id":"1","mode":"snip","silent":null,"title":"T","url":"https://a.test/"}"#;
        assert!(matches!(serde_json::from_str(m).unwrap(), FromBrowser::Begin { silent: None, .. }));
        let ready = ToBrowser::Ready { version: "1".into(), max_height: 9 };
        assert_eq!(serde_json::to_string(&ready).unwrap(), r#"{"type":"ready","version":"1","maxHeight":9}"#);
    }
}
