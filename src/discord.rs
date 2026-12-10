use serde_json::json;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Public hosted "Minecraft" Discord Rich Presence Application ID (CraftPresence default).
/// Works out of the box without requiring users to register a developer app; users can also override it.
pub const DEFAULT_DISCORD_APP_ID: &str = "1580689719099002923";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordActivity {
    pub details: String,
    pub state: String,
    pub start_timestamp: u64,
    pub custom_client_id: Option<String>,
}

enum RpcMsg {
    Set(DiscordActivity),
    Clear,
    Shutdown,
}

struct DiscordRpcInner {
    tx: Sender<RpcMsg>,
}

impl Drop for DiscordRpcInner {
    fn drop(&mut self) {
        let _ = self.tx.send(RpcMsg::Shutdown);
    }
}

#[derive(Clone)]
pub struct DiscordRpcController {
    inner: Arc<DiscordRpcInner>,
}

impl DiscordRpcController {
    pub fn spawn(on_status: Arc<dyn Fn(bool, String) + Send + Sync>) -> Self {
        let (tx, rx) = mpsc::channel::<RpcMsg>();
        std::thread::Builder::new()
            .name("axylauncher-discord-rpc".to_string())
            .spawn(move || rpc_worker_loop(rx, on_status))
            .ok();
        Self {
            inner: Arc::new(DiscordRpcInner { tx }),
        }
    }

    pub fn set_launcher_presence(
        &self,
        enabled: bool,
        detailed: bool,
        active_tab: i32,
        selected_inst: Option<(&str, &str, &str)>,
        custom_client_id: &str,
        start_ts: u64,
    ) {
        if !enabled {
            let _ = self.inner.tx.send(RpcMsg::Clear);
            return;
        }
        let (details, state) = if !detailed {
            (
                "AxyLauncher".to_string(),
                crate::i18n::translate_current("В лаунчере").to_string(),
            )
        } else {
            match active_tab {
                5 => match selected_inst {
                    Some((name, mc, loader)) => (
                        format!(
                            "{} {}",
                            crate::i18n::translate_current("Настраивает сборку:"),
                            name
                        ),
                        format!("Minecraft {} • {}", mc, loader),
                    ),
                    None => (
                        crate::i18n::translate_current("Настраивает сборку").to_string(),
                        "AxyLauncher".to_string(),
                    ),
                },
                3 => (
                    crate::i18n::translate_current("Настраивает AxyLauncher").to_string(),
                    crate::i18n::translate_current("В настройках лаунчера").to_string(),
                ),
                1 => (
                    crate::i18n::translate_current("Управляет аккаунтами").to_string(),
                    "AxyLauncher".to_string(),
                ),
                2 => (
                    crate::i18n::translate_current("Читает новости Minecraft").to_string(),
                    "AxyLauncher".to_string(),
                ),
                4 => (
                    crate::i18n::translate_current("Просматривает консоль и логи").to_string(),
                    "AxyLauncher".to_string(),
                ),
                _ => match selected_inst {
                    Some((name, mc, loader)) => (
                        crate::i18n::translate_current("В меню AxyLauncher").to_string(),
                        format!(
                            "{} {} ({} • {})",
                            crate::i18n::translate_current("Выбрано:"),
                            name,
                            mc,
                            loader
                        ),
                    ),
                    None => (
                        crate::i18n::translate_current("В меню AxyLauncher").to_string(),
                        crate::i18n::translate_current("Выбор сборки Minecraft").to_string(),
                    ),
                },
            }
        };
        let cid = custom_client_id.trim();
        let _ = self.inner.tx.send(RpcMsg::Set(DiscordActivity {
            details,
            state,
            start_timestamp: start_ts,
            custom_client_id: if cid.is_empty() {
                None
            } else {
                Some(cid.to_string())
            },
        }));
    }

    pub fn set_game_presence(
        &self,
        enabled: bool,
        detailed: bool,
        inst_name: &str,
        mc_version: &str,
        loader: &str,
        custom_client_id: &str,
    ) {
        if !enabled {
            let _ = self.inner.tx.send(RpcMsg::Clear);
            return;
        }
        let now_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (details, state) = if detailed {
            (
                format!(
                    "{} {}",
                    crate::i18n::translate_current("Играет:"),
                    inst_name
                ),
                format!("Minecraft {} • {}", mc_version, loader),
            )
        } else {
            (
                crate::i18n::translate_current("Играет в Minecraft").to_string(),
                "AxyLauncher".to_string(),
            )
        };
        let cid = custom_client_id.trim();
        let _ = self.inner.tx.send(RpcMsg::Set(DiscordActivity {
            details,
            state,
            start_timestamp: now_ts,
            custom_client_id: if cid.is_empty() {
                None
            } else {
                Some(cid.to_string())
            },
        }));
    }

    #[allow(dead_code)]
    pub fn clear(&self) {
        let _ = self.inner.tx.send(RpcMsg::Clear);
    }
}

trait IpcStream: Read + Write + Send {
    fn set_nonblocking_mode(&mut self, nonblocking: bool);
    /// Non-blocking poll for an incoming IPC frame:
    /// - `Ok(Some((op, body)))`: a complete frame was read
    /// - `Ok(None)`: no frame currently waiting
    /// - `Err(e)`: pipe/socket disconnected or I/O error
    fn try_read_frame(&mut self) -> std::io::Result<Option<(u32, String)>>;
}

#[cfg(unix)]
impl IpcStream for std::os::unix::net::UnixStream {
    fn set_nonblocking_mode(&mut self, nonblocking: bool) {
        let _ = self.set_nonblocking(nonblocking);
    }

    fn try_read_frame(&mut self) -> std::io::Result<Option<(u32, String)>> {
        self.set_nonblocking(true)?;
        let mut header = [0u8; 8];
        let first = match self.read(&mut header) {
            Ok(0) => {
                let _ = self.set_nonblocking(false);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "Discord IPC socket closed",
                ));
            }
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let _ = self.set_nonblocking(false);
                return Ok(None);
            }
            Err(e) => {
                let _ = self.set_nonblocking(false);
                return Err(e);
            }
        };
        // Switch back to blocking (with timeout) to finish reading the frame atomically
        self.set_nonblocking(false)?;
        if first < 8 {
            self.read_exact(&mut header[first..])?;
        }
        let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if len > 256 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Discord IPC frame too large",
            ));
        }
        let mut buf = vec![0u8; len];
        if len > 0 {
            self.read_exact(&mut buf)?;
        }
        Ok(Some((opcode, String::from_utf8_lossy(&buf).into_owned())))
    }
}

#[cfg(windows)]
mod win_pipe {
    use super::{read_ipc_frame, IpcStream};
    use std::ffi::c_void;
    use std::io::{self, Read, Write};
    use std::ptr;
    use std::time::{Duration, Instant};

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
    pub const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_PIPE_BUSY: u32 = 231;
    const ERROR_MORE_DATA: u32 = 234;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: *mut c_void,
        ) -> *mut c_void;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn ReadFile(
            h_file: *mut c_void,
            lp_buffer: *mut c_void,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            h_file: *mut c_void,
            lp_buffer: *const c_void,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn GetLastError() -> u32;
        fn SetNamedPipeHandleState(
            h_named_pipe: *mut c_void,
            lp_mode: *const u32,
            lp_max_collection_count: *const u32,
            lp_collect_data_timeout: *const u32,
        ) -> i32;
        fn PeekNamedPipe(
            h_named_pipe: *mut c_void,
            lp_buffer: *mut c_void,
            n_buffer_size: u32,
            lp_bytes_read: *mut u32,
            lp_total_bytes_avail: *mut u32,
            lp_bytes_left_this_message: *mut u32,
        ) -> i32;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
    }

    pub fn open_named_pipe(pipe_path: &str) -> io::Result<WinPipeStream> {
        let wide: Vec<u16> = pipe_path.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let mut last_err: u32 = 0;
            for _attempt in 0..5 {
                let handle = CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                );
                if handle != INVALID_HANDLE_VALUE {
                    // Best-effort byte-stream read mode; read_raw also handles ERROR_MORE_DATA
                    let mode = PIPE_READMODE_BYTE;
                    let _ = SetNamedPipeHandleState(handle, &mode, ptr::null(), ptr::null());
                    return Ok(WinPipeStream::new(handle));
                }
                last_err = GetLastError();
                if last_err == ERROR_PIPE_BUSY {
                    if WaitNamedPipeW(wide.as_ptr(), 1000) == 0 {
                        last_err = GetLastError();
                        break;
                    }
                    continue;
                }
                break;
            }
            Err(io::Error::from_raw_os_error(last_err as i32))
        }
    }

    pub struct WinPipeStream {
        handle: *mut c_void,
        nonblocking: bool,
        read_timeout: Option<Duration>,
    }

    // Exclusively owned Win32 named pipe HANDLE is safe to send across threads
    unsafe impl Send for WinPipeStream {}

    impl Drop for WinPipeStream {
        fn drop(&mut self) {
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = INVALID_HANDLE_VALUE;
            }
        }
    }

    impl WinPipeStream {
        pub fn new(handle: *mut c_void) -> Self {
            Self {
                handle,
                nonblocking: false,
                read_timeout: Some(Duration::from_millis(3000)),
            }
        }

        fn peek_avail(&self) -> io::Result<u32> {
            let mut avail: u32 = 0;
            let ok = unsafe {
                PeekNamedPipe(
                    self.handle,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut avail,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(avail)
            }
        }

        fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut bytes_read: u32 = 0;
            let to_read = buf.len().min(u32::MAX as usize) as u32;
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr() as *mut c_void,
                    to_read,
                    &mut bytes_read,
                    ptr::null_mut(),
                )
            };
            if ok != 0 {
                Ok(bytes_read as usize)
            } else {
                let err = unsafe { GetLastError() };
                // On message-mode pipes where SetNamedPipeHandleState wasn't allowed,
                // reading an 8-byte header returns FALSE + ERROR_MORE_DATA with bytes_read == 8.
                if err == ERROR_MORE_DATA && bytes_read > 0 {
                    Ok(bytes_read as usize)
                } else {
                    Err(io::Error::from_raw_os_error(err as i32))
                }
            }
        }
    }

    impl Read for WinPipeStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.nonblocking {
                let avail = self.peek_avail()?;
                if avail == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "Named pipe has no data available",
                    ));
                }
                return self.read_raw(buf);
            }

            if let Some(timeout) = self.read_timeout {
                let start = Instant::now();
                loop {
                    let avail = self.peek_avail()?;
                    if avail > 0 {
                        return self.read_raw(buf);
                    }
                    if start.elapsed() >= timeout {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Timed out waiting for Discord IPC pipe",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }

            self.read_raw(buf)
        }
    }

    impl Write for WinPipeStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut written: u32 = 0;
            let to_write = buf.len().min(u32::MAX as usize) as u32;
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    buf.as_ptr() as *const c_void,
                    to_write,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if ok != 0 {
                Ok(written as usize)
            } else {
                Err(io::Error::last_os_error())
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            // Do NOT call FlushFileBuffers on a Windows named pipe (it blocks until the server reads)
            Ok(())
        }
    }

    impl IpcStream for WinPipeStream {
        fn set_nonblocking_mode(&mut self, nonblocking: bool) {
            self.nonblocking = nonblocking;
        }

        fn try_read_frame(&mut self) -> io::Result<Option<(u32, String)>> {
            let avail = self.peek_avail()?;
            if avail < 8 {
                return Ok(None);
            }
            let prev = self.nonblocking;
            self.nonblocking = false;
            let res = read_ipc_frame(self);
            self.nonblocking = prev;
            res.map(Some)
        }
    }
}

/// Enumerate all candidate Discord IPC socket paths on Linux (native, Flatpak, Vesktop, ArmCord, Snap, /tmp) & macOS.
pub fn candidate_unix_ipc_paths() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();

    if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        dirs.push(xdg.clone());
        dirs.push(xdg.join("app/com.discordapp.Discord"));
        dirs.push(xdg.join("app/com.discordapp.DiscordCanary"));
        dirs.push(xdg.join("app/com.discordapp.DiscordPTB"));
        dirs.push(xdg.join("app/dev.vencord.Vesktop"));
        dirs.push(xdg.join("app/xyz.armcord.ArmCord"));
        dirs.push(xdg.join("app/io.github.spacingbat3.webcord"));
        dirs.push(xdg.join("app/io.github.equicord.equibop"));
        dirs.push(xdg.join("app/org.equicord.Equibop"));
        dirs.push(xdg.join("snap.discord"));
        dirs.push(xdg.join("snap.discord-canary"));
    }

    // Fallback to /run/user/<uid> on Linux if XDG_RUNTIME_DIR wasn't inherited
    if cfg!(target_os = "linux") {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:") {
                    if let Some(uid_str) = rest.split_whitespace().next() {
                        let run_user = PathBuf::from(format!("/run/user/{}", uid_str));
                        if !dirs.contains(&run_user) {
                            dirs.push(run_user.clone());
                            dirs.push(run_user.join("app/com.discordapp.Discord"));
                            dirs.push(run_user.join("app/dev.vencord.Vesktop"));
                            dirs.push(run_user.join("snap.discord"));
                        }
                    }
                    break;
                }
            }
        }
    }

    for env_key in ["TMPDIR", "TMP", "TEMP"] {
        if let Some(t) = std::env::var_os(env_key).map(PathBuf::from) {
            if !dirs.contains(&t) {
                dirs.push(t);
            }
        }
    }

    for extra in [
        "/tmp",
        "/tmp/snap.discord",
        "/tmp/snap-private-tmp/snap.discord/tmp",
    ] {
        let p = PathBuf::from(extra);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }

    let mut sockets = Vec::new();
    for d in dirs {
        for i in 0..10 {
            sockets.push(d.join(format!("discord-ipc-{}", i)));
        }
    }
    sockets
}

pub fn write_ipc_frame<W: Write>(stream: &mut W, opcode: u32, payload: &str) -> std::io::Result<()> {
    let bytes = payload.as_bytes();
    let mut frame = Vec::with_capacity(8 + bytes.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(bytes);
    stream.write_all(&frame)?;
    stream.flush()
}

pub fn read_ipc_frame<R: Read>(stream: &mut R) -> std::io::Result<(u32, String)> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > 256 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Discord IPC frame too large",
        ));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok((opcode, String::from_utf8_lossy(&buf).into_owned()))
}

fn is_ipc_error_frame(body: &str) -> bool {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        val["evt"].as_str() == Some("ERROR")
    } else {
        body.contains("\"evt\":\"ERROR\"")
    }
}

#[cfg(unix)]
pub fn connect_unix_path_and_handshake(
    path: &std::path::Path,
    client_id: &str,
) -> Option<std::os::unix::net::UnixStream> {
    let mut stream = std::os::unix::net::UnixStream::connect(path).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(1500)));
    let hs = json!({
        "v": 1,
        "client_id": client_id,
    })
    .to_string();
    write_ipc_frame(&mut stream, 0, &hs).ok()?;
    let (op, body) = read_ipc_frame(&mut stream).ok()?;
    if op == 1 && !is_ipc_error_frame(&body) {
        Some(stream)
    } else {
        None
    }
}

fn open_discord_ipc(
    _custom_client_id: Option<&str>,
) -> Result<(Box<dyn IpcStream>, String), String> {
    let ids_to_try: Vec<&str> = vec![DEFAULT_DISCORD_APP_ID];

    #[cfg(unix)]
    {
        let candidates = candidate_unix_ipc_paths();
        for cid in ids_to_try {
            for sock_path in &candidates {
                if !sock_path.exists() {
                    continue;
                }
                if let Some(s) = connect_unix_path_and_handshake(sock_path, cid) {
                    return Ok((Box::new(s), cid.to_string()));
                }
            }
        }
    }

    #[cfg(windows)]
    {
        let mut last_detail: Option<String> = None;
        let mut access_denied = false;
        for cid in ids_to_try {
            for i in 0..10 {
                let pipe_path = format!(r"\\.\pipe\discord-ipc-{}", i);
                match win_pipe::open_named_pipe(&pipe_path) {
                    Ok(mut stream) => {
                        let hs = json!({ "v": 1, "client_id": cid }).to_string();
                        if let Err(e) = write_ipc_frame(&mut stream, 0, &hs) {
                            last_detail = Some(format!(
                                "handshake write failed on {}: {}",
                                pipe_path, e
                            ));
                            continue;
                        }
                        match read_ipc_frame(&mut stream) {
                            Ok((1, body)) if !is_ipc_error_frame(&body) => {
                                return Ok((Box::new(stream), cid.to_string()));
                            }
                            Ok((op, body)) => {
                                last_detail = Some(format!(
                                    "handshake rejected on {} (op={}): {}",
                                    pipe_path, op, body
                                ));
                            }
                            Err(e) => {
                                last_detail = Some(format!(
                                    "handshake read failed on {}: {}",
                                    pipe_path, e
                                ));
                            }
                        }
                    }
                    Err(e) => {
                        let code = e.raw_os_error();
                        if code == Some(win_pipe::ERROR_ACCESS_DENIED as i32) {
                            access_denied = true;
                        } else if code != Some(2) {
                            // Record non-ERROR_FILE_NOT_FOUND failures for diagnostics
                            last_detail = Some(format!("open {} failed: {}", pipe_path, e));
                        }
                    }
                }
            }
        }
        if access_denied {
            return Err(
                "[Discord RPC] Access denied to Discord pipe (ERROR_ACCESS_DENIED): run Discord and AxyLauncher with the same privilege level (both standard user or both administrator)."
                    .to_string(),
            );
        }
        if let Some(detail) = last_detail {
            return Err(format!("[Discord RPC] Connection error: {}", detail));
        }
    }

    Err(
        "[Discord RPC] No running Discord / Vesktop client found (discord-ipc-0..9)."
            .to_string(),
    )
}

fn clamp_discord_field(s: &str) -> String {
    let trimmed = s.trim();
    let count = trimmed.chars().count();
    if count > 128 {
        let mut out: String = trimmed.chars().take(125).collect();
        out.push_str("...");
        out
    } else if count < 2 {
        format!("{} ", trimmed)
    } else {
        trimmed.to_string()
    }
}

pub fn build_set_activity_payload(
    act: Option<&DiscordActivity>,
    nonce: u64,
    include_assets: bool,
) -> String {
    let pid = std::process::id();
    match act {
        Some(a) => {
            let mut activity = serde_json::Map::new();
            activity.insert("type".to_string(), json!(0));
            activity.insert("details".to_string(), json!(clamp_discord_field(&a.details)));
            activity.insert("state".to_string(), json!(clamp_discord_field(&a.state)));
            activity.insert("timestamps".to_string(), json!({ "start": a.start_timestamp }));
            if include_assets {
                activity.insert(
                    "assets".to_string(),
                    json!({
                        "large_image": "grass",
                        "large_text": "AxyLauncher"
                    }),
                );
            }
            json!({
                "cmd": "SET_ACTIVITY",
                "args": {
                    "pid": pid,
                    "activity": serde_json::Value::Object(activity)
                },
                "nonce": nonce.to_string(),
            })
            .to_string()
        }
        None => json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": pid,
                "activity": null
            },
            "nonce": nonce.to_string(),
        })
        .to_string(),
    }
}

fn rpc_worker_loop(
    rx: mpsc::Receiver<RpcMsg>,
    on_status: Arc<dyn Fn(bool, String) + Send + Sync>,
) {
    let mut conn: Option<(Box<dyn IpcStream>, String)> = None;
    let mut desired: Option<DiscordActivity> = None;
    let mut nonce: u64 = 1;
    let mut last_connected: Option<bool> = None;

    let report_status = |connected: bool, msg: String, last: &mut Option<bool>| {
        if *last != Some(connected) {
            *last = Some(connected);
            on_status(connected, msg);
        }
    };

    loop {
        match rx.recv_timeout(Duration::from_secs(4)) {
            Ok(RpcMsg::Shutdown) => {
                if let Some((mut stream, _)) = conn.take() {
                    stream.set_nonblocking_mode(false);
                    let _ = write_ipc_frame(
                        &mut stream,
                        1,
                        &build_set_activity_payload(None, nonce, false),
                    );
                    let _ = write_ipc_frame(&mut stream, 2, "{}");
                }
                break;
            }
            Ok(RpcMsg::Clear) => {
                desired = None;
                if let Some((mut stream, _)) = conn.take() {
                    stream.set_nonblocking_mode(false);
                    let _ = write_ipc_frame(
                        &mut stream,
                        1,
                        &build_set_activity_payload(None, nonce, false),
                    );
                    nonce += 1;
                    let _ = write_ipc_frame(&mut stream, 2, "{}");
                }
                report_status(false, "[Discord RPC] Disabled in settings.".to_string(), &mut last_connected);
            }
            Ok(RpcMsg::Set(act)) => {
                // Coalesce queued updates to the latest one
                let mut current = Some(act);
                while let Ok(next_msg) = rx.try_recv() {
                    match next_msg {
                        RpcMsg::Set(a) => current = Some(a),
                        RpcMsg::Clear => current = None,
                        RpcMsg::Shutdown => return,
                    }
                }
                match current {
                    Some(latest) => {
                        let wanted_cid = latest
                            .custom_client_id
                            .as_deref()
                            .unwrap_or(DEFAULT_DISCORD_APP_ID);
                        if let Some((_, ref active_cid)) = conn {
                            if active_cid != wanted_cid {
                                conn = None;
                            }
                        }
                        if conn.is_some() && desired.as_ref() == Some(&latest) {
                            continue;
                        }
                        desired = Some(latest);
                        let (ok, status_msg) = send_or_reconnect(&mut conn, desired.as_ref(), &mut nonce);
                        report_status(ok, status_msg, &mut last_connected);
                    }
                    None => {
                        desired = None;
                        if let Some((mut stream, _)) = conn.take() {
                            stream.set_nonblocking_mode(false);
                            let _ = write_ipc_frame(
                                &mut stream,
                                1,
                                &build_set_activity_payload(None, nonce, false),
                            );
                            nonce += 1;
                            let _ = write_ipc_frame(&mut stream, 2, "{}");
                        }
                        report_status(false, "[Discord RPC] Disabled.".to_string(), &mut last_connected);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if desired.is_some() {
                    if let Some((ref mut stream, _)) = conn {
                        // Drain incoming frames, reply to PINGs, and detect broken pipe / EOF immediately
                        let mut broken = false;
                        loop {
                            match stream.try_read_frame() {
                                Ok(Some((3, payload))) => {
                                    stream.set_nonblocking_mode(false);
                                    if write_ipc_frame(stream, 4, &payload).is_err() {
                                        broken = true;
                                        break;
                                    }
                                }
                                Ok(Some((2, _))) => {
                                    broken = true;
                                    break;
                                }
                                Ok(Some(_)) => {}
                                Ok(None) => break,
                                Err(_) => {
                                    broken = true;
                                    break;
                                }
                            }
                        }
                        if broken {
                            conn = None;
                        }
                    }
                    if conn.is_none() {
                        let (ok, status_msg) = send_or_reconnect(&mut conn, desired.as_ref(), &mut nonce);
                        report_status(ok, status_msg, &mut last_connected);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn read_activity_response(stream: &mut Box<dyn IpcStream>) -> std::io::Result<(u32, String)> {
    // Handle interleaved PINGs before the SET_ACTIVITY response
    for _ in 0..4 {
        let (op, body) = read_ipc_frame(stream)?;
        if op == 3 {
            write_ipc_frame(stream, 4, &body)?;
            continue;
        }
        return Ok((op, body));
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "Too many interleaved PING frames",
    ))
}

fn send_or_reconnect(
    conn: &mut Option<(Box<dyn IpcStream>, String)>,
    desired: Option<&DiscordActivity>,
    nonce: &mut u64,
) -> (bool, String) {
    let Some(act) = desired else {
        return (false, String::new());
    };
    if conn.is_none() {
        match open_discord_ipc(act.custom_client_id.as_deref()) {
            Ok(c) => *conn = Some(c),
            Err(msg) => return (false, msg),
        }
    }
    let Some((ref mut stream, ref active_cid)) = conn else {
        return (
            false,
            "[Discord RPC] No running Discord / Vesktop client found (discord-ipc-0..9)."
                .to_string(),
        );
    };

    stream.set_nonblocking_mode(false);
    let use_assets = active_cid == DEFAULT_DISCORD_APP_ID;
    let payload = build_set_activity_payload(Some(act), *nonce, use_assets);
    *nonce += 1;
    if let Err(e) = write_ipc_frame(stream, 1, &payload) {
        *conn = None;
        return (
            false,
            format!("[Discord RPC] Lost connection to IPC socket: {}", e),
        );
    }

    match read_activity_response(stream) {
        Ok((2, body)) => {
            *conn = None;
            (false, format!("[Discord RPC] Discord closed connection: {}", body))
        }
        Ok((_op, resp)) if is_ipc_error_frame(&resp) => {
            if use_assets {
                // Retry once without `assets` in case Discord rejects asset key
                let fallback_payload = build_set_activity_payload(Some(act), *nonce, false);
                *nonce += 1;
                if write_ipc_frame(stream, 1, &fallback_payload).is_ok() {
                    if let Ok((op2, resp2)) = read_activity_response(stream) {
                        if op2 != 2 && !is_ipc_error_frame(&resp2) {
                            return (
                                true,
                                format!("[Discord RPC] Connected (App ID: {}).", active_cid),
                            );
                        }
                    }
                }
            }
            *conn = None;
            (false, format!("[Discord RPC] Discord rejected activity: {}", resp))
        }
        Ok(_) => (
            true,
            format!("[Discord RPC] Connected (App ID: {}).", active_cid),
        ),
        Err(e) => {
            *conn = None;
            (false, format!("[Discord RPC] No response from Discord IPC: {}", e))
        }
    }
}
