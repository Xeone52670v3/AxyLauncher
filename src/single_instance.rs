use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Guards single-instance execution of AxyLauncher.
/// On Unix, uses a local Unix domain socket. On non-Unix (Windows), uses a local loopback TCP listener
/// whose bound port is recorded in a small lock file inside the config/runtime directory.
pub struct SingleInstanceGuard {
    #[cfg(unix)]
    socket_path: PathBuf,
    #[cfg(not(unix))]
    port_file_path: PathBuf,
    stop_flag: Arc<AtomicBool>,
    focus_callback: Arc<Mutex<Option<Box<dyn Fn() + Send + 'static>>>>,
}

pub enum SingleInstanceOutcome {
    Primary(SingleInstanceGuard),
    SecondaryNotified,
}

impl SingleInstanceGuard {
    /// Register a callback invoked whenever a second launcher instance asks to focus this window.
    pub fn set_on_focus<F: Fn() + Send + 'static>(&self, cb: F) {
        if let Ok(mut slot) = self.focus_callback.lock() {
            *slot = Some(Box::new(cb));
        }
    }

    /// Try to acquire the default single-instance lock for AxyLauncher.
    pub fn try_acquire_default() -> SingleInstanceOutcome {
        Self::try_acquire_at(default_ipc_path())
    }

    /// Try to acquire a single-instance lock at a specific path (useful for tests).
    pub fn try_acquire_at(path: PathBuf) -> SingleInstanceOutcome {
        #[cfg(unix)]
        {
            Self::try_acquire_unix(path)
        }
        #[cfg(not(unix))]
        {
            Self::try_acquire_loopback(path)
        }
    }

    #[cfg(unix)]
    fn try_acquire_unix(socket_path: PathBuf) -> SingleInstanceOutcome {
        use std::os::unix::net::{UnixListener, UnixStream};

        if let Some(parent) = socket_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        // First check if a live primary instance is already listening
        if socket_path.exists() {
            if let Ok(mut stream) = UnixStream::connect(&socket_path) {
                let _ = stream.write_all(b"FOCUS\n");
                let _ = stream.flush();
                return SingleInstanceOutcome::SecondaryNotified;
            }
            // Stale socket left over after crash — clean it up
            let _ = std::fs::remove_file(&socket_path);
        }

        let listener = match UnixListener::bind(&socket_path) {
            Ok(l) => l,
            Err(_) => {
                // Race condition: another instance bound simultaneously
                if let Ok(mut stream) = UnixStream::connect(&socket_path) {
                    let _ = stream.write_all(b"FOCUS\n");
                    return SingleInstanceOutcome::SecondaryNotified;
                }
                // If bind still fails (e.g. restrictive sandbox), fall back to running normally
                return SingleInstanceOutcome::Primary(Self {
                    socket_path,
                    stop_flag: Arc::new(AtomicBool::new(true)),
                    focus_callback: Arc::new(Mutex::new(None)),
                });
            }
        };

        let _ = listener.set_nonblocking(true);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let focus_callback: Arc<Mutex<Option<Box<dyn Fn() + Send + 'static>>>> =
            Arc::new(Mutex::new(None));

        let stop_bg = stop_flag.clone();
        let cb_bg = focus_callback.clone();
        std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 64];
                        let _ = stream.read(&mut buf);
                        if let Ok(guard) = cb_bg.lock() {
                            if let Some(cb) = guard.as_ref() {
                                cb();
                            }
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(120));
                    }
                    Err(_) => break,
                }
            }
        });

        SingleInstanceOutcome::Primary(Self {
            socket_path,
            stop_flag,
            focus_callback,
        })
    }

    #[cfg(not(unix))]
    fn try_acquire_loopback(port_file_path: PathBuf) -> SingleInstanceOutcome {
        use std::net::{TcpListener, TcpStream};

        if let Some(parent) = port_file_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        if let Ok(raw) = std::fs::read_to_string(&port_file_path) {
            if let Ok(port) = raw.trim().parse::<u16>() {
                if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
                    let _ = stream.write_all(b"FOCUS\n");
                    let _ = stream.flush();
                    return SingleInstanceOutcome::SecondaryNotified;
                }
            }
        }

        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(_) => {
                return SingleInstanceOutcome::Primary(Self {
                    port_file_path,
                    stop_flag: Arc::new(AtomicBool::new(true)),
                    focus_callback: Arc::new(Mutex::new(None)),
                });
            }
        };

        if let Ok(addr) = listener.local_addr() {
            let _ = std::fs::write(&port_file_path, addr.port().to_string());
        }
        let _ = listener.set_nonblocking(true);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let focus_callback: Arc<Mutex<Option<Box<dyn Fn() + Send + 'static>>>> =
            Arc::new(Mutex::new(None));

        let stop_bg = stop_flag.clone();
        let cb_bg = focus_callback.clone();
        std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 64];
                        let _ = stream.read(&mut buf);
                        if let Ok(guard) = cb_bg.lock() {
                            if let Some(cb) = guard.as_ref() {
                                cb();
                            }
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(120));
                    }
                    Err(_) => break,
                }
            }
        });

        SingleInstanceOutcome::Primary(Self {
            port_file_path,
            stop_flag,
            focus_callback,
        })
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.socket_path);
        #[cfg(not(unix))]
        let _ = std::fs::remove_file(&self.port_file_path);
    }
}

fn default_ipc_path() -> PathBuf {
    #[cfg(unix)]
    {
        if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
            if !runtime_dir.trim().is_empty() {
                return PathBuf::from(runtime_dir).join("axylauncher.sock");
            }
        }
        let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
        std::env::temp_dir().join(format!("axylauncher-{}.sock", user))
    }
    #[cfg(not(unix))]
    {
        crate::config_store::get_config_dir().join("axylauncher.ipc.port")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_instance_notifies_primary() {
        let ipc_path = std::env::temp_dir().join(format!(
            "axylauncher_si_test_{}.sock",
            uuid::Uuid::new_v4()
        ));

        let primary = match SingleInstanceGuard::try_acquire_at(ipc_path.clone()) {
            SingleInstanceOutcome::Primary(g) => g,
            SingleInstanceOutcome::SecondaryNotified => {
                panic!("First acquisition should be primary")
            }
        };

        let notified = Arc::new(AtomicBool::new(false));
        let notified_bg = notified.clone();
        primary.set_on_focus(move || {
            notified_bg.store(true, Ordering::SeqCst);
        });

        let second = SingleInstanceGuard::try_acquire_at(ipc_path.clone());
        assert!(matches!(second, SingleInstanceOutcome::SecondaryNotified));

        // Wait up to 1 second for the background thread to fire the focus callback
        for _ in 0..20 {
            if notified.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(notified.load(Ordering::SeqCst));

        drop(primary);
        let _ = std::fs::remove_file(&ipc_path);
    }
}
