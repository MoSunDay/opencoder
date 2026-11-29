//! Process-level timing contract for the TUI: startup to first frame and
//! every exit path must complete within 3 s — with another process on the
//! same workdir's store (a second TUI, or a writer holding the store's write
//! lock) and even while a turn is in flight.
//!
//! Runs the real binary under a real pty (util-linux `script -q -f`) with a
//! fresh HOME whose config points at a local stall server, so the full app
//! (not the onboarding wizard) starts. Measures: the product's own
//! `first frame in Xms` line in tui.log (clocked from process entry) and the
//! wall-clock pty markers `?1049h` (alt-screen enter) / `?1049l` (leave) /
//! child exit.
//!
//! Skips (not fails) when pty tooling is unavailable (non-Linux / minimal
//! images). macOS also skips: BSD `script(1)` has no util-linux `-q -f -c`
//! syntax.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "tui_startup_exit_timing_e2e/parse.rs"]
mod parse;

use parse::nth_first_frame_ms;

const BIN: &str = env!("CARGO_BIN_EXE_opencoder");
/// Product budget: startup → first frame, and every exit path.
const BUDGET: Duration = Duration::from_secs(3);
/// Ceiling for "must eventually happen" waits that are not themselves the
/// measure (generous so a loaded CI box fails on the budget assert, with the
/// measured value, rather than on the harness).
const CEILING: Duration = Duration::from_secs(60);

const ENTER_ALT: &[u8] = b"\x1b[?1049h";
const LEAVE_ALT: &[u8] = b"\x1b[?1049l";

/// Kill-and-reap on drop so a failing assert never leaks processes.
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn have(tool: &str) -> bool {
    Command::new("which")
        .arg(tool)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn pty_harness_available() -> bool {
    if cfg!(target_os = "macos") {
        return false;
    }
    have("script")
}

/// Fresh HOME with a ready provider config: `build_ready_client` succeeds and
/// the chat loop (not the wizard) owns the terminal. `addr` is the stall
/// server below; the key is a placeholder for the local stub.
fn prepared_home(addr: SocketAddr) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home tmp");
    let config_dir = home.path().join(".opencoder");
    std::fs::create_dir_all(&config_dir).expect("mkdir config dir");
    std::fs::write(
        config_dir.join("config.json"),
        format!(r#"{{"provider":{{"base_url":"http://{addr}/v1","api_key":"local-stub"}}}}"#),
    )
    .expect("write config");
    home
}

/// A local "provider" that accepts connections, drains the request and never
/// answers, so a submitted turn stays in flight until cancelled. The channel
/// reports every accepted connection.
fn stall_server() -> (SocketAddr, mpsc::Receiver<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stall server");
    let addr = listener.local_addr().expect("stall server addr");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = tx.send(());
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                // Hold the request open; the client cancels on quit.
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                }
            });
        }
    });
    (addr, rx)
}

fn tui_log(home: &Path) -> PathBuf {
    home.join(".local/share/opencoder/tui.log")
}

struct Tui {
    proc: Proc,
    captured: Arc<Mutex<Vec<u8>>>,
    stdin: ChildStdin,
    spawned: Instant,
}

/// Spawn the TUI under a pty; `spawned` is the clock every measure starts from.
fn spawn_tui(home: &Path, workdir: &Path) -> Tui {
    let cmd = format!("exec {BIN} tui --workdir {}", workdir.display());
    let spawned = Instant::now();
    let mut child = Command::new("script")
        .args(["-q", "-f", "-c", &cmd, "/dev/null"])
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("TERM", "xterm-256color")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn script");
    let stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&captured);
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => sink.lock().unwrap().extend_from_slice(&buf[..n]),
            }
        }
    });
    Tui {
        proc: Proc(child),
        captured,
        stdin,
        spawned,
    }
}

impl Tui {
    fn contains(&self, needle: &[u8]) -> bool {
        self.captured
            .lock()
            .unwrap()
            .windows(needle.len())
            .any(|w| w == needle)
    }

    fn send(&mut self, bytes: &[u8]) {
        self.stdin.write_all(bytes).expect("write to pty stdin");
        self.stdin.flush().expect("flush pty stdin");
    }

    /// Spawn → first appearance of `needle` in the pty output.
    fn wait_marker(&self, needle: &[u8], what: &str) -> Duration {
        let deadline = Instant::now() + CEILING;
        while Instant::now() < deadline {
            if self.contains(needle) {
                return self.spawned.elapsed();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what} in pty output");
    }

    /// `from` → process exit (the `script` wrapper reaped).
    fn wait_exit(&mut self, from: Instant, what: &str) -> Duration {
        let deadline = Instant::now() + CEILING;
        loop {
            if self.proc.0.try_wait().expect("try_wait").is_some() {
                return from.elapsed();
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Ctrl+D quits both the chat composer (empty input) and a running turn.
    fn quit(&mut self, what: &str) -> Duration {
        self.send(b"\x04");
        let left = self.wait_marker(LEAVE_ALT, &format!("{what}: leave alt screen"));
        let exited = self.wait_exit(self.spawned, what);
        assert!(left <= exited, "alt screen must be left before exit");
        exited
    }
}

/// Wait for the n-th `first frame in Xms` metric and assert it is on budget.
fn assert_first_frame_within_budget(home: &Path, nth: usize, what: &str) -> u64 {
    let deadline = Instant::now() + CEILING;
    loop {
        let log = std::fs::read_to_string(tui_log(home)).unwrap_or_default();
        if let Some(ms) = nth_first_frame_ms(&log, nth) {
            assert!(
                ms <= BUDGET.as_millis() as u64,
                "{what}: first frame took {ms}ms (budget {}ms)",
                BUDGET.as_millis()
            );
            return ms;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: no `first frame` line in {}",
            tui_log(home).display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn assert_within_budget(elapsed: Duration, what: &str) {
    assert!(
        elapsed <= BUDGET,
        "{what}: took {elapsed:?} (budget {BUDGET:?})"
    );
}

/// Cold start on an idle machine baseline: first frame and idle exit.
#[test]
fn startup_and_idle_quit_stay_within_three_seconds() {
    if !pty_harness_available() {
        eprintln!("skipping: script not available");
        return;
    }
    let (addr, _accepted) = stall_server();
    let home = prepared_home(addr);
    let workdir = tempfile::tempdir().expect("workdir tmp");
    let mut tui = spawn_tui(home.path(), workdir.path());

    let alt = tui.wait_marker(ENTER_ALT, "alt-screen enter");
    let frame = assert_first_frame_within_budget(home.path(), 0, "cold start");
    eprintln!("cold start: alt screen {alt:?}, first frame {frame}ms");
    assert_within_budget(alt, "startup to alt screen");

    let exit = tui.quit("idle quit");
    eprintln!("idle quit: {exit:?}");
    assert_within_budget(exit, "idle quit (Ctrl+D → exit)");
}

/// A second TUI on the same workdir (same store) must not wait on the first
/// one: startup performs no write transaction, so there is nothing to contend
/// for and the first frame stays on budget.
#[test]
fn concurrent_same_workdir_startup_stays_within_three_seconds() {
    if !pty_harness_available() {
        eprintln!("skipping: script not available");
        return;
    }
    let (addr, _accepted) = stall_server();
    let home = prepared_home(addr);
    let workdir = tempfile::tempdir().expect("workdir tmp");

    let mut first = spawn_tui(home.path(), workdir.path());
    assert_first_frame_within_budget(home.path(), 0, "first instance");

    let mut second = spawn_tui(home.path(), workdir.path());
    let alt = second.wait_marker(ENTER_ALT, "second instance alt-screen enter");
    let frame = assert_first_frame_within_budget(home.path(), 1, "second instance");
    eprintln!("concurrent start: alt screen {alt:?}, first frame {frame}ms");
    assert_within_budget(alt, "second instance startup to alt screen");

    let exit = second.quit("second instance quit");
    assert_within_budget(exit, "second instance quit");
    let exit = first.quit("first instance quit");
    assert_within_budget(exit, "first instance quit");
}

/// A writer holding the store's `BEGIN IMMEDIATE` lock (another process's
/// long transaction) must not delay startup: the warm open is read-only and
/// the session row is created lazily by the first record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn startup_under_a_held_write_lock_stays_within_three_seconds() {
    if !pty_harness_available() {
        eprintln!("skipping: script not available");
        return;
    }
    let (addr, _accepted) = stall_server();
    let home = prepared_home(addr);
    let workdir = tempfile::tempdir().expect("workdir tmp");

    // Bootstrap the store once so the measured start is a warm open.
    let mut boot = spawn_tui(home.path(), workdir.path());
    assert_first_frame_within_budget(home.path(), 0, "bootstrap run");
    boot.quit("bootstrap run quit");
    // The log's first-frame counter restarts per process; the measured run is
    // the second line in the shared log. The store lives under the spawned
    // process's data root (`XDG_DATA_HOME`), so resolve it against `home`.
    let db = home
        .path()
        .join(".local/share/opencoder")
        .join(opencoder_core::data_dir::workdir_hash(workdir.path()))
        .join("opencoder.db");
    assert!(db.is_file(), "store not created at {}", db.display());

    let database = opencoder_database::Database::open(&db)
        .await
        .expect("open store as a second writer");
    let lock = database.connect().await.expect("lock connection");
    lock.execute("BEGIN IMMEDIATE", ())
        .await
        .expect("take the write lock");

    let mut tui = spawn_tui(home.path(), workdir.path());
    let alt = tui.wait_marker(ENTER_ALT, "locked-store alt-screen enter");
    let frame = assert_first_frame_within_budget(home.path(), 1, "locked-store start");
    eprintln!("locked store start: alt screen {alt:?}, first frame {frame}ms");
    assert_within_budget(alt, "locked-store startup to alt screen");

    lock.execute("ROLLBACK", ())
        .await
        .expect("release the write lock");
    drop(lock);
    drop(database);

    let exit = tui.quit("quit after locked start");
    assert_within_budget(exit, "quit after locked start");
}

/// Quitting mid-turn: Ctrl+D cancels the in-flight request and the process
/// exits on budget instead of waiting for the model, the final flush or a
/// cooperative worker that never returns.
#[test]
fn quit_mid_turn_stays_within_three_seconds() {
    if !pty_harness_available() {
        eprintln!("skipping: script not available");
        return;
    }
    let (addr, accepted) = stall_server();
    let home = prepared_home(addr);
    let workdir = tempfile::tempdir().expect("workdir tmp");
    let mut tui = spawn_tui(home.path(), workdir.path());
    assert_first_frame_within_budget(home.path(), 0, "mid-turn run");

    // Submit a prompt; the stall server reports the connection once the turn
    // is genuinely in flight.
    tui.send(b"hold this thought\r");
    accepted
        .recv_timeout(CEILING)
        .expect("turn never reached the stall server");
    let quit_at = Instant::now();
    tui.send(b"\x04");
    let left = tui.wait_marker(LEAVE_ALT, "mid-turn quit: leave alt screen");
    let exited = tui.wait_exit(quit_at, "mid-turn quit");
    eprintln!("mid-turn quit: alt screen left {left:?} after spawn, exit {exited:?} after Ctrl+D");
    assert_within_budget(exited, "mid-turn quit (Ctrl+D → exit)");
}
