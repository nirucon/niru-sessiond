//! The host: one thread per task, a single event loop that restarts the
//! tasks that fail and answers `niru-sessiond status`.

use crate::tasks::{self, Entry, Selection};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use x11rb::connection::Connection as _;

/// The first restart waits this long; every failure doubles it.
const BACKOFF_FIRST: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// A task that ran this long before it failed starts again at the first
/// backoff: it was not failing in a loop.
const HEALTHY_RUN: Duration = Duration::from_secs(60);
/// More failures than this within [`FAILURE_WINDOW`] and the task is left
/// stopped (`niru-sessiond restart TASK` tries again).
const FAILURE_LIMIT: usize = 5;
const FAILURE_WINDOW: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Exit(i32),
    Panic(String),
}

impl Outcome {
    fn describe(&self) -> String {
        match self {
            Outcome::Exit(code) => format!("ended with status {code}"),
            Outcome::Panic(msg) => format!("panicked: {msg}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    /// Waiting for its restart after a failure.
    Waiting,
    /// Too many failures in a row; left stopped.
    Failed,
    /// Ended with status 0; nothing to do.
    Stopped,
    /// Not selected on the command line.
    Disabled,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Waiting => "restarting",
            State::Failed => "failed",
            State::Stopped => "stopped",
            State::Disabled => "off",
        }
    }
}

/// The restart decision for one task, apart from threads so it can be tested.
#[derive(Debug, Default)]
pub struct Policy {
    failures: VecDeque<Instant>,
    backoff: Option<Duration>,
}

impl Policy {
    /// What to do after the task ended: `None` leaves it stopped, otherwise
    /// the delay before the restart.
    pub fn after(&mut self, outcome: &Outcome, ran: Duration, now: Instant) -> Option<Duration> {
        if *outcome == Outcome::Exit(0) {
            return None;
        }
        while self
            .failures
            .front()
            .is_some_and(|t| now.duration_since(*t) > FAILURE_WINDOW)
        {
            self.failures.pop_front();
        }
        self.failures.push_back(now);
        if self.failures.len() > FAILURE_LIMIT {
            return None;
        }
        let next = match self.backoff {
            Some(previous) if ran < HEALTHY_RUN => (previous * 2).min(BACKOFF_MAX),
            _ => BACKOFF_FIRST,
        };
        self.backoff = Some(next);
        Some(next)
    }

    pub fn reset(&mut self) {
        self.failures.clear();
        self.backoff = None;
    }
}

struct Task {
    name: &'static str,
    entry: Entry,
    state: State,
    /// Bumped on every start, so a late report from an old run is ignored.
    generation: u64,
    started: Option<Instant>,
    started_wall: u64,
    restarts: u32,
    due: Option<Instant>,
    last: Option<String>,
    tid: Arc<AtomicI32>,
    policy: Policy,
    /// Test hook: panic on the first start (NIRU_SESSIOND_TEST_PANIC).
    inject_panic: bool,
}

struct Report {
    index: usize,
    generation: u64,
    outcome: Outcome,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "(no message)".into()
    }
}

struct Host {
    tasks: Vec<Task>,
    reports_tx: mpsc::Sender<Report>,
    reports: mpsc::Receiver<Report>,
    /// (read end, write end): a task thread writes one byte when it ends.
    wake: (RawFd, RawFd),
    started: Instant,
}

impl Host {
    fn start(&mut self, index: usize) {
        let t = &mut self.tasks[index];
        t.generation += 1;
        t.state = State::Running;
        t.started = Some(Instant::now());
        t.started_wall = unix_now();
        t.due = None;
        t.tid.store(0, Ordering::Relaxed);
        let entry = Arc::clone(&t.entry);
        let tid = Arc::clone(&t.tid);
        let tx = self.reports_tx.clone();
        let wake = self.wake.1;
        let generation = t.generation;
        let inject = std::mem::take(&mut t.inject_panic);
        let name = t.name;
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                // SAFETY: gettid has no preconditions.
                tid.store(unsafe { libc::gettid() }, Ordering::Relaxed);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    if inject {
                        panic!("forced by NIRU_SESSIOND_TEST_PANIC");
                    }
                    entry()
                }));
                let outcome = match result {
                    Ok(code) => Outcome::Exit(code),
                    Err(payload) => Outcome::Panic(panic_message(payload.as_ref())),
                };
                let _ = tx.send(Report {
                    index,
                    generation,
                    outcome,
                });
                // SAFETY: a one-byte write to the pipe the host owns.
                unsafe { libc::write(wake, [1u8].as_ptr().cast(), 1) };
            });
        if let Err(e) = spawned {
            eprintln!("niru-sessiond: cannot start the {name} task: {e}");
            let t = &mut self.tasks[index];
            t.state = State::Waiting;
            t.due = Some(Instant::now() + BACKOFF_MAX);
            t.last = Some(format!("cannot start a thread: {e}"));
        } else if self.tasks[index].restarts > 0 {
            eprintln!(
                "niru-sessiond: {name} started again (restart {})",
                self.tasks[index].restarts
            );
        }
    }

    fn ended(&mut self, report: Report) {
        let t = &mut self.tasks[report.index];
        if report.generation != t.generation || t.state != State::Running {
            return;
        }
        t.tid.store(0, Ordering::Relaxed);
        let now = Instant::now();
        let ran = t.started.map(|s| now.duration_since(s)).unwrap_or_default();
        let what = report.outcome.describe();
        match t.policy.after(&report.outcome, ran, now) {
            None if report.outcome == Outcome::Exit(0) => {
                eprintln!("niru-sessiond: {} {what}; not restarted", t.name);
                t.state = State::Stopped;
            }
            None => {
                eprintln!(
                    "niru-sessiond: {} {what}; it failed {FAILURE_LIMIT} times in {} minutes and is left stopped (niru-sessiond restart {} tries again)",
                    t.name,
                    FAILURE_WINDOW.as_secs() / 60,
                    t.name
                );
                t.state = State::Failed;
            }
            Some(delay) => {
                eprintln!(
                    "niru-sessiond: {} {what}; restarting in {} s",
                    t.name,
                    delay.as_secs()
                );
                t.state = State::Waiting;
                t.due = Some(now + delay);
            }
        }
        t.last = Some(what);
    }

    /// Milliseconds until the next restart is due, or -1 (sleep until an
    /// event) when none is.
    fn timeout_ms(&self) -> i32 {
        let now = Instant::now();
        self.tasks
            .iter()
            .filter_map(|t| t.due)
            .map(|d| {
                d.saturating_duration_since(now)
                    .as_millis()
                    .min(i32::MAX as u128) as i32
            })
            .min()
            .unwrap_or(-1)
    }

    fn restart_due(&mut self) {
        let now = Instant::now();
        for i in 0..self.tasks.len() {
            if self.tasks[i].state == State::Waiting && self.tasks[i].due.is_some_and(|d| d <= now)
            {
                self.tasks[i].restarts += 1;
                self.start(i);
            }
        }
    }

    fn status_text(&self) -> String {
        let mut out = format!(
            "niru-sessiond {}: running (pid {}, up {}, {}, {} threads)\n",
            crate::VERSION,
            std::process::id(),
            human_duration(self.started.elapsed()),
            rss_text(),
            thread_count(),
        );
        for t in &self.tasks {
            let mut line = format!("  {:<10} {:<10}", t.name, t.state.word());
            match t.state {
                State::Running => {
                    let ran = t.started.map(|s| s.elapsed()).unwrap_or_default();
                    line.push_str(&format!(" up {}", human_duration(ran)));
                }
                State::Waiting => {
                    let left = t
                        .due
                        .map(|d| d.saturating_duration_since(Instant::now()))
                        .unwrap_or_default();
                    line.push_str(&format!(" in {} s", left.as_secs()));
                }
                _ => {}
            }
            if t.restarts > 0 {
                line.push_str(&format!(", restarts {}", t.restarts));
            }
            if let (Some(last), true) = (&t.last, t.state != State::Disabled) {
                line.push_str(&format!(", last: {last}"));
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }

    fn status_json(&self) -> String {
        let tasks: Vec<String> = self
            .tasks
            .iter()
            .map(|t| {
                let next = t
                    .due
                    .map(|d| d.saturating_duration_since(Instant::now()).as_secs().to_string())
                    .unwrap_or_else(|| "null".into());
                let tid = match t.tid.load(Ordering::Relaxed) {
                    0 => "null".to_string(),
                    n => n.to_string(),
                };
                format!(
                    "{{\"name\":{},\"state\":{},\"since\":{},\"thread\":{},\"restarts\":{},\"restart_in\":{},\"last\":{}}}",
                    json_str(t.name),
                    json_str(t.state.word()),
                    if t.started_wall == 0 { "null".into() } else { t.started_wall.to_string() },
                    tid,
                    t.restarts,
                    next,
                    t.last.as_deref().map(json_str).unwrap_or_else(|| "null".into()),
                )
            })
            .collect();
        format!(
            "{{\"version\":{},\"pid\":{},\"uptime\":{},\"rss_kb\":{},\"threads\":{},\"tasks\":[{}]}}\n",
            json_str(crate::VERSION),
            std::process::id(),
            self.started.elapsed().as_secs(),
            rss_kb().map(|k| k.to_string()).unwrap_or_else(|| "null".into()),
            thread_count(),
            tasks.join(",")
        )
    }

    fn command(&mut self, line: &str) -> String {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some("status"), _) => self.status_text(),
            (Some("status-json"), _) => self.status_json(),
            (Some("restart"), Some(name)) => {
                let Some(i) = self.tasks.iter().position(|t| t.name == name) else {
                    return format!("error: no such task: {name}\n");
                };
                match self.tasks[i].state {
                    State::Running => format!("{name} is running\n"),
                    State::Disabled => format!("error: {name} is not enabled in this session\n"),
                    _ => {
                        self.tasks[i].policy.reset();
                        self.tasks[i].restarts += 1;
                        self.start(i);
                        format!("{name} started\n")
                    }
                }
            }
            _ => "error: unknown command\n".into(),
        }
    }

    fn serve_client(&mut self, mut stream: UnixStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        let mut line = String::new();
        {
            let mut reader = BufReader::new(&stream);
            if reader.read_line(&mut line).is_err() {
                return;
            }
        }
        let reply = self.command(line.trim());
        let _ = stream.write_all(reply.as_bytes());
    }
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn human_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    }
}

fn proc_status_value(key: &str) -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix(key))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
}

fn rss_kb() -> Option<u64> {
    proc_status_value("VmRSS:")
}

fn rss_text() -> String {
    match rss_kb() {
        Some(kb) => format!("RSS {:.1} MB", kb as f64 / 1024.0),
        None => "RSS unknown".into(),
    }
}

fn thread_count() -> u64 {
    proc_status_value("Threads:").unwrap_or(0)
}

/// One instance per display: an advisory lock held for the life of the host.
fn take_instance_lock() -> Result<Option<std::fs::File>, String> {
    let dir = crate::runtime_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let path = dir.join(format!("{}.lock", crate::display_key()));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    // A host that is being replaced (`niructl restart-wm`) can hold the lock
    // for a moment after its main thread has ended, until its last thread is
    // gone: wait up to two seconds before giving up. The holder's PID is in
    // the file; a host that is not ending keeps the lock and this one stops.
    let mut tries = 0;
    // SAFETY: flock on a descriptor this function owns.
    while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let holder = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| t.trim().parse::<i32>().ok());
        // SAFETY: kill with signal 0 only checks that the process exists.
        let holder_ending = holder.is_some_and(|pid| {
            (unsafe { libc::kill(pid, 0) } != 0)
                || std::fs::read_to_string(format!("/proc/{pid}/status")).is_ok_and(|s| {
                    s.lines()
                        .any(|l| l.starts_with("State:") && l.contains('Z'))
                })
        });
        tries += 1;
        if !holder_ending || tries > 40 {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = file.set_len(0);
    let _ = writeln!(&file, "{}", std::process::id());
    Ok(Some(file))
}

fn wake_pipe() -> Result<(RawFd, RawFd), String> {
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills the two descriptors.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(format!(
            "cannot create a pipe: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok((fds[0], fds[1]))
}

fn drain(fd: RawFd) {
    let mut buf = [0u8; 64];
    // SAFETY: reads into a local buffer from a non-blocking pipe.
    while unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
}

/// Run the host until the X session ends. Returns the process status.
pub fn run(selection: Selection) -> i32 {
    let _instance = match take_instance_lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            let lock = crate::runtime_dir().join(format!("{}.lock", crate::display_key()));
            let pid = std::fs::read_to_string(lock).unwrap_or_default();
            println!(
                "niru-sessiond already runs for this display (pid {})",
                pid.trim()
            );
            return 0;
        }
        Err(e) => {
            eprintln!("niru-sessiond: {e}");
            return 1;
        }
    };
    // Its own X connection only tells the host when the session ends; it
    // selects no events. Without one (no DISPLAY) the tasks that need X fail
    // on their own and the host runs until it is stopped.
    let x = match x11rb::connect(None) {
        Ok((x, _)) => Some(x),
        Err(e) => {
            eprintln!("niru-sessiond: no X display ({e}); running until stopped");
            None
        }
    };
    let socket = crate::socket_path();
    let _ = std::fs::remove_file(&socket);
    let listener = match UnixListener::bind(&socket) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("niru-sessiond: cannot listen on {}: {e}", socket.display());
            return 1;
        }
    };
    let _ = listener.set_nonblocking(true);
    let wake = match wake_pipe() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("niru-sessiond: {e}");
            return 1;
        }
    };
    let inject = std::env::var("NIRU_SESSIOND_TEST_PANIC").unwrap_or_default();
    let inject: Vec<&str> = inject.split(',').map(str::trim).collect();
    let (reports_tx, reports) = mpsc::channel();
    let mut host = Host {
        tasks: tasks::ALL
            .iter()
            .map(|def| Task {
                name: def.name,
                entry: tasks::entry(def.name, &selection),
                state: State::Disabled,
                generation: 0,
                started: None,
                started_wall: 0,
                restarts: 0,
                due: None,
                last: None,
                tid: Arc::new(AtomicI32::new(0)),
                policy: Policy::default(),
                inject_panic: inject.contains(&def.name),
            })
            .collect(),
        reports_tx,
        reports,
        wake,
        started: Instant::now(),
    };
    let enabled: Vec<&str> = selection.enabled.clone();
    eprintln!(
        "niru-sessiond {}: tasks {}",
        crate::VERSION,
        if enabled.is_empty() {
            "none".to_string()
        } else {
            enabled.join(", ")
        }
    );
    for i in 0..host.tasks.len() {
        if selection.wants(host.tasks[i].name) {
            host.start(i);
        }
    }
    // -1: poll ignores the entry.
    let x_fd = x.as_ref().map_or(-1, |x| x.stream().as_raw_fd());
    loop {
        let mut fds = [
            libc::pollfd {
                fd: host.wake.0,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: x_fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let timeout = host.timeout_ms();
        // SAFETY: poll on descriptors owned for the life of this loop.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            eprintln!("niru-sessiond: poll failed: {err}");
            return 1;
        }
        if fds[0].revents != 0 {
            drain(host.wake.0);
            while let Ok(report) = host.reports.try_recv() {
                host.ended(report);
            }
        }
        if fds[1].revents != 0 {
            while let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(false);
                host.serve_client(stream);
            }
        }
        if let (true, Some(x)) = (fds[2].revents != 0, x.as_ref()) {
            // Anything the server sends unasked (MappingNotify) is dropped;
            // an error is the end of the session.
            loop {
                match x.poll_for_event() {
                    Ok(Some(_)) => continue,
                    Ok(None) => break,
                    Err(e) => {
                        eprintln!("niru-sessiond: the X display went away ({e}); ending");
                        let _ = std::fs::remove_file(&socket);
                        return 0;
                    }
                }
            }
            if fds[2].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                eprintln!("niru-sessiond: the X display went away; ending");
                let _ = std::fs::remove_file(&socket);
                return 0;
            }
        }
        host.restart_due();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_exit_is_not_restarted() {
        let mut p = Policy::default();
        assert_eq!(
            p.after(&Outcome::Exit(0), Duration::ZERO, Instant::now()),
            None
        );
    }

    #[test]
    fn failures_back_off_and_give_up() {
        let mut p = Policy::default();
        let t0 = Instant::now();
        let panic = Outcome::Panic("x".into());
        let mut delays = Vec::new();
        for i in 0..6 {
            delays.push(p.after(&panic, Duration::from_secs(1), t0 + Duration::from_secs(i)));
        }
        assert_eq!(
            delays,
            vec![
                Some(Duration::from_secs(1)),
                Some(Duration::from_secs(2)),
                Some(Duration::from_secs(4)),
                Some(Duration::from_secs(8)),
                Some(Duration::from_secs(16)),
                None
            ]
        );
    }

    #[test]
    fn a_healthy_run_resets_the_backoff_and_old_failures_expire() {
        let mut p = Policy::default();
        let t0 = Instant::now();
        let fail = Outcome::Exit(1);
        assert_eq!(p.after(&fail, Duration::ZERO, t0), Some(BACKOFF_FIRST));
        assert_eq!(p.after(&fail, Duration::ZERO, t0), Some(BACKOFF_FIRST * 2));
        assert_eq!(p.after(&fail, HEALTHY_RUN, t0), Some(BACKOFF_FIRST));
        // Eleven minutes later the old failures no longer count.
        let later = t0 + FAILURE_WINDOW + Duration::from_secs(60);
        for _ in 0..FAILURE_LIMIT {
            assert!(p.after(&fail, HEALTHY_RUN, later).is_some());
        }
        assert!(p.after(&fail, HEALTHY_RUN, later).is_none());
    }

    #[test]
    fn backoff_is_capped() {
        let mut p = Policy::default();
        let t0 = Instant::now();
        let mut last = None;
        // Failures far apart never reach the limit, so the delay keeps doubling.
        for i in 0..10 {
            last = p.after(
                &Outcome::Exit(1),
                Duration::ZERO,
                t0 + FAILURE_WINDOW * (i + 1) * 2,
            );
        }
        assert_eq!(last, Some(BACKOFF_MAX));
    }

    #[test]
    fn json_strings_are_escaped() {
        assert_eq!(json_str("a\"b\\c\nd\u{1}"), "\"a\\\"b\\\\c\\nd\\u0001\"");
    }

    #[test]
    fn a_panicking_task_is_caught_and_reported() {
        let (tx, rx) = mpsc::channel();
        let (r, w) = wake_pipe().unwrap();
        let mut host = Host {
            tasks: vec![Task {
                name: "clipboard",
                entry: Arc::new(|| panic!("boom")),
                state: State::Disabled,
                generation: 0,
                started: None,
                started_wall: 0,
                restarts: 0,
                due: None,
                last: None,
                tid: Arc::new(AtomicI32::new(0)),
                policy: Policy::default(),
                inject_panic: false,
            }],
            reports_tx: tx,
            reports: rx,
            wake: (r, w),
            started: Instant::now(),
        };
        host.start(0);
        let report = host.reports.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(report.outcome, Outcome::Panic("boom".into()));
        host.ended(report);
        assert_eq!(host.tasks[0].state, State::Waiting);
        assert!(host.timeout_ms() >= 0);
        assert!(host.status_text().contains("clipboard  restarting"));
        assert!(host.status_json().contains("\"state\":\"restarting\""));
    }
}
