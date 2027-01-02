use std::{
    collections::HashMap,
    net::TcpListener,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use super::AppState;
use crate::{
    events::Events,
    install::InstallState,
    kernel::{KernelConfig, KernelManager},
    management::ManagementCore,
};

pub(crate) async fn save_during_auth_probe<T>(
    state: &AppState,
    auth_started: std::sync::mpsc::Receiver<()>,
    release_auth: std::sync::mpsc::Sender<()>,
    save: impl FnOnce() -> tokio::task::JoinHandle<T>,
) -> T {
    use std::time::Duration;

    // The fixture releases auth after the settings response. The normal 300 ms
    // display timeout can expire during durable writes on a busy runner.
    let state = state.clone();
    let snapshot = tokio::task::spawn_blocking(move || {
        super::status::render_snapshot_with_auth_timeout(&state, Duration::from_secs(10))
    });
    auth_started
        .recv_timeout(Duration::from_secs(2))
        .expect("snapshot must reach the auth probe before saving settings");

    let response = tokio::time::timeout(Duration::from_secs(3), async { save().await }).await;
    let snapshot_was_blocked = !snapshot.is_finished();
    release_auth.send(()).unwrap();
    let body: serde_json::Value = serde_json::from_str(&snapshot.await.unwrap()).unwrap();
    let response = response
        .expect("settings must complete before releasing auth")
        .expect("settings task must not panic");
    assert!(snapshot_was_blocked, "snapshot must remain blocked on auth");
    assert_eq!(body["authStatus"], "protected");
    response
}

struct PortReservation {
    id: u64,
    listener: TcpListener,
}

fn port_reservations() -> &'static Mutex<HashMap<u16, PortReservation>> {
    static RESERVATIONS: OnceLock<Mutex<HashMap<u16, PortReservation>>> = OnceLock::new();
    RESERVATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_port_reservation_id() -> u64 {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

fn port_reservation_id(port: u16) -> Option<u64> {
    port_reservations()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&port)
        .map(|reservation| reservation.id)
}

pub(crate) fn is_fixture_port(port: u16) -> bool {
    port_reservation_id(port).is_some()
}

pub(crate) fn retain_fixture_listener(port: u16, listener: &TcpListener) {
    let id = port_reservation_id(port).unwrap_or_else(next_port_reservation_id);
    port_reservations()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(
            port,
            PortReservation {
                id,
                listener: listener.try_clone().unwrap(),
            },
        );
}

pub(crate) fn free_port() -> u16 {
    loop {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        if matches!(port, 18088 | 18099 | 18100) {
            continue;
        }
        port_reservations()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(
                port,
                PortReservation {
                    id: next_port_reservation_id(),
                    listener,
                },
            );
        return port;
    }
}

pub(crate) fn release_port_reservation(port: u16) -> TcpListener {
    port_reservations()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&port)
        .unwrap_or_else(|| panic!("no test port reservation exists for {port}"))
        .listener
}

pub(crate) fn serve_reserved_port(port: u16) -> TestServer {
    let reservation = port_reservations()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&port)
        .unwrap_or_else(|| panic!("no test port reservation exists for {port}"));
    TestServer::from_listener(reservation.listener)
}

pub(crate) fn free_port_other_than(other: u16) -> u16 {
    loop {
        let port = free_port();
        if port != other {
            return port;
        }
        release_port_reservation(port);
    }
}

#[test]
fn free_port_reservation_lives_until_test_dir_drops() {
    let port = free_port();
    let port_reservation = port_reservation_id(port).unwrap();
    let first_bind = TcpListener::bind(("127.0.0.1", port)).unwrap_err();
    assert_eq!(first_bind.kind(), std::io::ErrorKind::AddrInUse);

    let dir = TestDir::new("port-reservation");
    let state = dir.state(port);
    let supervisor_port = state.supervisor_port;
    let supervisor_reservation = port_reservation_id(supervisor_port).unwrap();
    let state_bind = TcpListener::bind(("127.0.0.1", port)).unwrap_err();
    assert_eq!(state_bind.kind(), std::io::ErrorKind::AddrInUse);
    let supervisor_bind = TcpListener::bind(("127.0.0.1", supervisor_port)).unwrap_err();
    assert_eq!(supervisor_bind.kind(), std::io::ErrorKind::AddrInUse);
    drop(state);
    assert_eq!(port_reservation_id(port), Some(port_reservation));
    assert_eq!(
        port_reservation_id(supervisor_port),
        Some(supervisor_reservation)
    );
    drop(dir);

    assert_ne!(port_reservation_id(port), Some(port_reservation));
    assert_ne!(
        port_reservation_id(supervisor_port),
        Some(supervisor_reservation)
    );
}

#[test]
fn test_dir_does_not_release_replaced_port_reservation() {
    let dir = TestDir::new("replaced-port-reservation");
    let port = free_port();
    dir.track_reserved_port(port);
    let replacement_id = next_port_reservation_id();
    {
        let mut reservations = port_reservations()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = reservations.remove(&port).unwrap();
        reservations.insert(
            port,
            PortReservation {
                id: replacement_id,
                listener: previous.listener,
            },
        );
    }
    drop(dir);

    assert_eq!(port_reservation_id(port), Some(replacement_id));
    release_port_reservation(port);
}

#[test]
fn free_port_excludes_fixed_application_ports() {
    for _ in 0..8 {
        let port = free_port();
        assert!(port > 0);
        assert!(!matches!(port, 18088 | 18099 | 18100));
    }
}

pub(crate) struct TestDir(pub(crate) std::path::PathBuf, Mutex<Vec<(u16, u64)>>);

impl TestDir {
    pub(crate) fn new(label: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "qwenpaw-api-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path, Mutex::new(Vec::new()))
    }

    fn track_reserved_port(&self, port: u16) {
        if let Some(reservation_id) = port_reservation_id(port) {
            let mut ports = self.1.lock().unwrap_or_else(|error| error.into_inner());
            if !ports
                .iter()
                .any(|(reserved_port, _)| *reserved_port == port)
            {
                ports.push((port, reservation_id));
            }
        }
    }

    pub(crate) fn state(&self, port: u16) -> AppState {
        let supervisor_port = free_port_other_than(port);
        self.track_reserved_port(port);
        self.track_reserved_port(supervisor_port);
        let home = self.0.join("home");
        let var = self.0.join("var");
        let share = self.0.join("share");
        for path in [&home, &var, &share] {
            std::fs::create_dir_all(path).unwrap();
        }
        AppState {
            core: ManagementCore {
                kernel: Arc::new(
                    KernelManager::new(
                        KernelConfig {
                            venv_dir: home.join("venv").to_string_lossy().into_owned(),
                            pid_file: var.join("kernel.pid").to_string_lossy().into_owned(),
                            log_file: var.join("kernel.log").to_string_lossy().into_owned(),
                            share_dir: share.to_string_lossy().into_owned(),
                            etc_dir: self.0.to_string_lossy().into_owned(),
                            log_level: "info".into(),
                        },
                        port,
                    )
                    .with_console_root(self.0.join("www/dsh-web")),
                ),
                install: InstallState::new(Arc::new(|_| {}), Arc::new(|| Ok(0))),
                events: Events::new(),
                var_dir: var.to_string_lossy().into_owned(),
                home_dir: home.to_string_lossy().into_owned(),
                share_dir: share.to_string_lossy().into_owned(),
                etc_dir: self.0.to_string_lossy().into_owned(),
                ui_config_file: self.0.join("ui-config").to_string_lossy().into_owned(),
                kernel_log: var.join("kernel.log").to_string_lossy().into_owned(),
                operations: Arc::new(tokio::sync::Mutex::new(())),
                supervisor_port,
            },
            token: "test-token".into(),
            auth_cache: Default::default(),
            auth_gate_client: Default::default(),
            metrics: Default::default(),
            settings_job: Default::default(),
            web_proxy: None,
        }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let ports = self.1.get_mut().unwrap_or_else(|error| error.into_inner());
        let mut reservations = port_reservations()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for (port, reservation_id) in ports.drain(..) {
            if matches!(reservations.get(&port), Some(reservation) if reservation.id == reservation_id)
            {
                reservations.remove(&port);
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct TestServer {
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    port: u16,
}

impl TestServer {
    pub(crate) fn from_listener(listener: TcpListener) -> Self {
        let port = listener.local_addr().unwrap().port();
        retain_fixture_listener(port, &listener);
        listener.set_nonblocking(true).unwrap();
        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let worker = std::thread::spawn(move || {
            use std::io::{Read, Write};
            while !thread_shutdown.load(std::sync::atomic::Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ =
                            stream.set_read_timeout(Some(std::time::Duration::from_millis(300)));
                        let mut request = [0; 4096];
                        let size = stream.read(&mut request).unwrap_or_default();
                        let body: &[u8] = if request[..size].starts_with(b"GET /api/version ") {
                            br#"{"version":"2.3.0","fnos_core_ready":true}"#
                        } else {
                            br#"{"enabled":true,"has_users":true}"#
                        };
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(body);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            shutdown,
            worker: Some(worker),
            port,
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        port_reservations()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.port);
    }
}

pub(crate) fn install_python(dir: &TestDir, state: &AppState, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = std::path::Path::new(&state.home_dir).join("venv/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let python = bin.join("python3");
    std::fs::write(
        &python,
        format!(
            "#!/usr/bin/python3\nimport pathlib, sys\nroot = pathlib.Path({})\nif '-c' in sys.argv:\n    print('2.3.0')\n    sys.exit(0)\n{body}",
            serde_json::to_string(&dir.0.to_string_lossy()).unwrap()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let python_template = serde_json::to_string(&python.to_string_lossy()).unwrap();
    let base_python = dir.0.join("base-python");
    std::fs::write(
        &base_python,
        format!(
            "#!/usr/bin/python3\nimport pathlib, shutil, sys\nif sys.argv[1:] == ['--version']:\n    print('Python 3.12.0')\n    sys.exit(0)\nif len(sys.argv) < 4 or sys.argv[1:3] != ['-m', 'venv']:\n    sys.exit(2)\nbin_dir = pathlib.Path(sys.argv[3]) / 'bin'\nbin_dir.mkdir(parents=True)\nshutil.copy2({python_template}, bin_dir / 'python3')\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&base_python, std::fs::Permissions::from_mode(0o755)).unwrap();
    state.install.set_base_python(base_python);
    python
}

pub(crate) struct ChildGuard(pub(crate) std::process::Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) struct KernelGuard(pub(crate) Arc<KernelManager>);

impl Drop for KernelGuard {
    fn drop(&mut self) {
        self.0.stop_sync();
    }
}
