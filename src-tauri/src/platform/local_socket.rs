//! Local sockets between the app and its helpers (the engine, the browser extension's relay): a
//! Unix domain socket, or a named pipe on Windows. Either way only the current user can connect.

use std::io::{Read, Write};
use std::path::Path;

use tokio::io::{AsyncRead, AsyncWrite};

/// One accepted connection.
pub trait LocalStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> LocalStream for T {}

/// What the engine is told to connect to for the socket at `path`. Windows keeps pipes in a
/// namespace of their own, shared by every user, so there the name is made from the path.
pub fn address(path: &Path) -> String {
    #[cfg(windows)]
    {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new(); // fixed keys: the same path, the same name
        path.hash(&mut hasher);
        format!(r"\\.\pipe\glyphio-bridge-{:016x}", hasher.finish())
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().into_owned()
    }
}

#[cfg(unix)]
pub struct LocalListener {
    inner: tokio::net::UnixListener,
}

#[cfg(unix)]
impl LocalListener {
    /// Bind `path`, replacing a socket left by an earlier run, with owner-only access: the
    /// socket accepts commands that pop windows over the user's screen.
    pub fn bind(path: &Path) -> anyhow::Result<Self> {
        let _ = std::fs::remove_file(path);
        let inner = tokio::net::UnixListener::bind(path)?;
        super::files::restrict_to_owner(path)?;
        Ok(Self { inner })
    }

    pub async fn accept(&mut self) -> anyhow::Result<Box<dyn LocalStream>> {
        let (stream, _) = self.inner.accept().await?;
        Ok(Box::new(stream))
    }
}

#[cfg(windows)]
pub use pipe::LocalListener;

#[cfg(windows)]
mod pipe {
    use std::path::Path;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    use super::LocalStream;

    pub struct LocalListener {
        name: String,
        /// The end the next client connects to. A pipe serves one client per instance, so
        /// there is always one waiting.
        next: NamedPipeServer,
    }

    impl LocalListener {
        /// Fails when the pipe already exists: someone else would be answering for Glyphio.
        pub fn bind(path: &Path) -> anyhow::Result<Self> {
            let name = super::address(path);
            let next = instance(&name, true)?;
            Ok(Self { name, next })
        }

        pub async fn accept(&mut self) -> anyhow::Result<Box<dyn LocalStream>> {
            self.next.connect().await?;
            let next = instance(&self.name, false)?;
            Ok(Box::new(std::mem::replace(&mut self.next, next)))
        }
    }

    /// One end of the pipe, open to this user alone and to no other computer.
    fn instance(name: &str, first: bool) -> anyhow::Result<NamedPipeServer> {
        let rule: Vec<u16> = format!("D:P(A;;GA;;;{})", crate::platform::windows::user_sid()?)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the descriptor is valid for the creation call and freed right after it.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(rule.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
            let mut attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: false.into(),
            };
            let made = ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(name, (&raw mut attributes).cast());
            LocalFree(Some(HLOCAL(descriptor.0)));
            Ok(made?)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        #[test]
        fn serves_one_client_after_another_and_cannot_be_bound_twice() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("bridge.sock");
            let rt = tokio::runtime::Builder::new_current_thread().enable_io().build().unwrap();
            rt.block_on(async {
                let mut listener = LocalListener::bind(&path).unwrap();
                assert!(LocalListener::bind(&path).is_err());
                for word in [b"one", b"two"] {
                    let name = super::super::address(&path);
                    // As the engine does it: a plain blocking open, on a thread of its own.
                    let client = std::thread::spawn(move || {
                        use std::io::{Read, Write};
                        let mut pipe = std::fs::OpenOptions::new().read(true).write(true).open(name).unwrap();
                        pipe.write_all(word).unwrap();
                        let mut back = [0u8; 3];
                        pipe.read_exact(&mut back).unwrap();
                        back
                    });
                    let mut stream = listener.accept().await.unwrap();
                    let mut buf = [0u8; 3];
                    stream.read_exact(&mut buf).await.unwrap();
                    stream.write_all(&buf).await.unwrap();
                    stream.flush().await.unwrap();
                    assert_eq!(&client.join().unwrap(), word);
                }
            });
        }
    }
}

/// The two directions of a blocking connection.
pub type Ends = (Box<dyn Read + Send>, Box<dyn Write + Send>);

/// Connect to a [`LocalListener`] from another process, without an async runtime.
pub fn connect(path: &Path) -> anyhow::Result<Ends> {
    #[cfg(unix)]
    {
        let stream = std::os::unix::net::UnixStream::connect(path)?;
        Ok((Box::new(stream.try_clone()?), Box::new(stream)))
    }
    #[cfg(windows)]
    {
        const ERROR_PIPE_BUSY: i32 = 231;
        let name = address(path);
        for _ in 0..50 {
            match std::fs::OpenOptions::new().read(true).write(true).open(&name) {
                // Between one client connecting and the next instance opening.
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => return Err(e.into()),
                Ok(pipe) => return Ok((Box::new(pipe.try_clone()?), Box::new(pipe))),
            }
        }
        anyhow::bail!("Glyphio is busy")
    }
}

/// The process that started this one, where the platform can say.
pub fn parent_pid() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(std::os::unix::process::parent_id())
    }
    #[cfg(windows)]
    {
        super::windows::browser_above()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn accepts_a_connection_on_an_owner_only_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bridge.sock");
        let rt = tokio::runtime::Builder::new_current_thread().enable_io().build().unwrap();
        rt.block_on(async {
            let mut listener = LocalListener::bind(&path).unwrap();
            assert_eq!(super::super::files::is_owner_only(&path), Some(true));
            let client = tokio::spawn({
                let path = path.clone();
                async move {
                    let mut s = tokio::net::UnixStream::connect(path).await.unwrap();
                    s.write_all(b"hi").await.unwrap();
                }
            });
            let mut stream = listener.accept().await.unwrap();
            let mut buf = [0u8; 2];
            stream.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"hi");
            client.await.unwrap();
        });
    }
}
