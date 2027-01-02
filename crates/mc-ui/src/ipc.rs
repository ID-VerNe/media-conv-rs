//! Per-user single-instance lock and local IPC file forwarding.
//!
//! - On Windows, uses a per-user named pipe (`\\.\pipe\media-conv-gui-<user>`)
//!   created with `FILE_FLAG_FIRST_PIPE_INSTANCE` so only one primary instance
//!   can own the endpoint while secondary Explorer launches forward their file
//!   arguments over the pipe and exit immediately.
//! - On Unix, uses a per-user Unix domain socket in `std::env::temp_dir()`.

use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
const FORWARD_TIMEOUT: Duration = Duration::from_millis(1500);
#[cfg(unix)]
const IO_TIMEOUT: Duration = Duration::from_millis(500);

pub enum InstanceRole {
    Primary(IpcServer),
    Forwarded,
}

pub struct IpcServer {
    inner: platform::Server,
}

impl IpcServer {
    /// Start listening for forwarded file lists on a background thread and wake
    /// the UI via `egui::Context::request_repaint`.
    pub fn start(self, ctx: egui::Context) -> Receiver<Vec<PathBuf>> {
        let (tx, rx) = mpsc::channel();
        let inner = self.inner;
        let _ = std::thread::Builder::new()
            .name("mc-ui-ipc".into())
            .spawn(move || {
                inner.serve(move |files| {
                    if !files.is_empty() && tx.send(files).is_ok() {
                        ctx.request_repaint();
                    }
                });
            });
        rx
    }
}

pub fn default_endpoint_name() -> String {
    let raw_user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "default".into());
    let sanitized: String = raw_user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(48)
        .collect();
    let user = if sanitized.is_empty() {
        "default"
    } else {
        sanitized.as_str()
    };
    format!("media-conv-gui-{user}")
}

/// Acquire the per-user single-instance endpoint or forward `files` to the
/// active primary instance.
pub fn acquire_or_forward(files: &[PathBuf]) -> InstanceRole {
    acquire_or_forward_named(&default_endpoint_name(), files)
}

pub fn acquire_or_forward_named(endpoint_name: &str, files: &[PathBuf]) -> InstanceRole {
    let payload = encode_paths(files);
    let deadline = Instant::now() + FORWARD_TIMEOUT;
    loop {
        match platform::try_bind(endpoint_name) {
            Ok(server) => return InstanceRole::Primary(IpcServer { inner: server }),
            Err(_) => {
                if platform::try_send(endpoint_name, &payload, deadline).is_ok() {
                    return InstanceRole::Forwarded;
                }
                if Instant::now() >= deadline {
                    // Fail open so a stale/broken endpoint never permanently blocks launching.
                    return InstanceRole::Primary(IpcServer {
                        inner: platform::Server::disabled(),
                    });
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        }
    }
}

fn encode_paths(files: &[PathBuf]) -> Vec<u8> {
    let strings: Vec<String> = files
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut bytes = serde_json::to_vec(&strings).unwrap_or_else(|_| b"[]".to_vec());
    bytes.push(b'\n');
    bytes
}

fn decode_paths(bytes: &[u8]) -> Vec<PathBuf> {
    let trimmed = std::str::from_utf8(bytes).unwrap_or_default().trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<String>>(trimmed)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

#[cfg(unix)]
mod platform {
    use super::{decode_paths, IO_TIMEOUT, MAX_PAYLOAD_BYTES};
    use std::io::{self, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    pub struct Server {
        listener: Option<UnixListener>,
        socket_path: Option<PathBuf>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            if let Some(path) = self.socket_path.take() {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    impl Server {
        pub fn disabled() -> Self {
            Self {
                listener: None,
                socket_path: None,
            }
        }

        pub fn serve(self, on_files: impl Fn(Vec<PathBuf>)) {
            let Some(listener) = self.listener.as_ref() else {
                return;
            };
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let mut buf = Vec::new();
                let mut limited = (&mut stream).take(MAX_PAYLOAD_BYTES as u64);
                if limited.read_to_end(&mut buf).is_ok() {
                    let files = decode_paths(&buf);
                    if !files.is_empty() {
                        on_files(files);
                    }
                }
            }
        }
    }

    fn socket_path(endpoint_name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("{endpoint_name}.sock"))
    }

    pub fn try_bind(endpoint_name: &str) -> io::Result<Server> {
        let path = socket_path(endpoint_name);
        match UnixListener::bind(&path) {
            Ok(listener) => Ok(Server {
                listener: Some(listener),
                socket_path: Some(path),
            }),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                // Check if the existing socket is live; if connection is refused, clean up stale file.
                match UnixStream::connect(&path) {
                    Ok(_) => Err(e),
                    Err(conn_err)
                        if matches!(
                            conn_err.kind(),
                            io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                        ) =>
                    {
                        let _ = std::fs::remove_file(&path);
                        let listener = UnixListener::bind(&path)?;
                        Ok(Server {
                            listener: Some(listener),
                            socket_path: Some(path),
                        })
                    }
                    Err(_) => Err(e),
                }
            }
            Err(e) => Err(e),
        }
    }

    pub fn try_send(endpoint_name: &str, payload: &[u8], deadline: Instant) -> io::Result<()> {
        let path = socket_path(endpoint_name);
        loop {
            match UnixStream::connect(&path) {
                Ok(mut stream) => {
                    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                    stream.write_all(payload)?;
                    stream.flush()?;
                    return Ok(());
                }
                Err(e) => {
                    if Instant::now() >= deadline {
                        return Err(e);
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::{decode_paths, MAX_PAYLOAD_BYTES};
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::io::{self, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const ERROR_NO_DATA: u32 = 232;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const BUFFER_SIZE: u32 = 64 * 1024;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> Handle;
        fn ConnectNamedPipe(h_named_pipe: Handle, lp_overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(h_named_pipe: Handle) -> i32;
        fn ReadFile(
            h_file: Handle,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
        fn GetLastError() -> u32;
    }

    pub struct Server {
        handle: Handle,
    }

    // SAFETY: The Win32 named pipe HANDLE is owned exclusively by `Server` and
    // moved once into the dedicated IPC listener thread.
    unsafe impl Send for Server {}

    impl Drop for Server {
        fn drop(&mut self) {
            if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
                // SAFETY: `self.handle` is a valid Win32 pipe handle owned by `Server`.
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = INVALID_HANDLE_VALUE;
            }
        }
    }

    impl Server {
        pub fn disabled() -> Self {
            Self {
                handle: INVALID_HANDLE_VALUE,
            }
        }

        pub fn serve(self, on_files: impl Fn(Vec<PathBuf>)) {
            if self.handle == INVALID_HANDLE_VALUE || self.handle.is_null() {
                return;
            }
            loop {
                // SAFETY: `self.handle` is a valid synchronous inbound named pipe handle.
                let connected = unsafe { ConnectNamedPipe(self.handle, std::ptr::null_mut()) };
                let ok = if connected != 0 {
                    true
                } else {
                    let err = unsafe { GetLastError() };
                    // `ERROR_PIPE_CONNECTED` means the client connected before `ConnectNamedPipe`.
                    // `ERROR_NO_DATA` means the client connected, wrote into the pipe buffer, and
                    // closed its handle before `ConnectNamedPipe`; buffered bytes are still
                    // readable via `ReadFile` and the pipe must be disconnected afterward.
                    err == ERROR_PIPE_CONNECTED || err == ERROR_NO_DATA
                };
                if !ok {
                    // SAFETY: Reset the pipe instance so an unexpected error cannot wedge it.
                    unsafe {
                        DisconnectNamedPipe(self.handle);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
                let mut payload = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let mut read = 0u32;
                    // SAFETY: `chunk` is a valid writable buffer of length 4096.
                    let res = unsafe {
                        ReadFile(
                            self.handle,
                            chunk.as_mut_ptr(),
                            chunk.len() as u32,
                            &mut read,
                            std::ptr::null_mut(),
                        )
                    };
                    if res == 0 || read == 0 {
                        break;
                    }
                    let take = (read as usize).min(MAX_PAYLOAD_BYTES.saturating_sub(payload.len()));
                    payload.extend_from_slice(&chunk[..take]);
                    if payload.len() >= MAX_PAYLOAD_BYTES {
                        break;
                    }
                }
                // SAFETY: Disconnect the client before awaiting the next connection.
                unsafe {
                    DisconnectNamedPipe(self.handle);
                }
                let files = decode_paths(&payload);
                if !files.is_empty() {
                    on_files(files);
                }
            }
        }
    }

    fn pipe_name(endpoint_name: &str) -> String {
        format!(r"\\.\pipe\{endpoint_name}")
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn try_bind(endpoint_name: &str) -> io::Result<Server> {
        let wide = to_wide(&pipe_name(endpoint_name));
        // SAFETY: `wide` is NUL-terminated UTF-16 and all flags are valid Win32 constants.
        let handle = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER_SIZE,
                BUFFER_SIZE,
                500,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Server { handle })
    }

    pub fn try_send(endpoint_name: &str, payload: &[u8], deadline: Instant) -> io::Result<()> {
        let name = pipe_name(endpoint_name);
        let wide = to_wide(&name);
        loop {
            match OpenOptions::new().write(true).open(&name) {
                Ok(mut file) => {
                    file.write_all(payload)?;
                    file.flush()?;
                    return Ok(());
                }
                Err(e) => {
                    if Instant::now() >= deadline {
                        return Err(e);
                    }
                    // SAFETY: `wide` is NUL-terminated UTF-16; timeout is bounded to 150ms.
                    unsafe {
                        WaitNamedPipeW(wide.as_ptr(), 150);
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    #[test]
    fn secondary_instance_forwards_paths_to_primary_listener_and_triggers_repaint() {
        let endpoint = format!("media-conv-gui-test-{}", uuid::Uuid::new_v4());
        let ctx = egui::Context::default();
        let repainted = Arc::new(AtomicBool::new(false));
        let flag = repainted.clone();
        ctx.set_request_repaint_callback(move |_| {
            flag.store(true, Ordering::SeqCst);
        });

        let primary = acquire_or_forward_named(&endpoint, &[]);
        let InstanceRole::Primary(server) = primary else {
            panic!("first caller should acquire primary instance");
        };
        let rx = server.start(ctx);

        let forwarded_paths = vec![PathBuf::from("clip.mp4"), PathBuf::from("photo.png")];
        let secondary = acquire_or_forward_named(&endpoint, &forwarded_paths);
        assert!(
            matches!(secondary, InstanceRole::Forwarded),
            "second caller should forward to primary"
        );

        let received = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("primary listener should receive forwarded paths");
        assert_eq!(received, forwarded_paths);
        let deadline = std::time::Instant::now() + Duration::from_millis(200);
        while !repainted.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            repainted.load(Ordering::SeqCst),
            "forwarding should request UI repaint"
        );
    }

    #[test]
    fn secondary_instance_forwarding_before_listener_starts_is_still_received() {
        let endpoint = format!("media-conv-gui-test-{}", uuid::Uuid::new_v4());
        let ctx = egui::Context::default();

        let primary = acquire_or_forward_named(&endpoint, &[]);
        let InstanceRole::Primary(server) = primary else {
            panic!("first caller should acquire primary instance");
        };

        // Forward before `server.start` spawns the background listener thread so
        // the client writes and closes before `ConnectNamedPipe` / `accept`.
        let first_batch = vec![PathBuf::from("early.mp4")];
        let early = acquire_or_forward_named(&endpoint, &first_batch);
        assert!(
            matches!(early, InstanceRole::Forwarded),
            "early caller should forward to primary"
        );

        let rx = server.start(ctx);
        let received = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("primary listener should drain payload written before serve started");
        assert_eq!(received, first_batch);

        // Verify the endpoint remains healthy for subsequent clients.
        let second_batch = vec![PathBuf::from("later.png")];
        let later = acquire_or_forward_named(&endpoint, &second_batch);
        assert!(
            matches!(later, InstanceRole::Forwarded),
            "subsequent caller should also forward to primary"
        );
        let received_second = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("primary listener should receive subsequent forwarded paths");
        assert_eq!(received_second, second_batch);
    }
}
