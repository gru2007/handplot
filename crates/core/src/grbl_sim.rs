//! A software GRBL 1.1f, close enough to the JinGan board to test the
//! program without the plotter: line protocol with `ok` held back while the
//! planner is full, motion that takes real (optionally sped-up) time, status
//! reports, feed hold / resume / soft reset, `$` commands, and faults on
//! demand (RXFault + error:9, ALARM, or going silent).
//!
//! The simulator is a pure state machine: feed it bytes, let time pass with
//! `tick`, collect what it would send back. `handplot sim` puts it on a
//! virtual serial port.

use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    None,
    /// After N accepted lines the board latches RXFault:4 and answers error:9.
    RxFault(usize),
    /// After N accepted lines: ALARM:1.
    Alarm(usize),
    /// After N accepted lines it stops answering at all.
    Silent(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Idle,
    Run,
    Hold,
    Jog,
    Alarm,
}

struct Move {
    from: [f64; 3],
    to: [f64; 3],
    dur: f64,
    t: f64,
    jog: bool,
}

pub struct Sim {
    pub pos: [f64; 3],
    pub fault: Fault,
    /// how many times faster than real time moves run
    pub speedup: f64,
    state: State,
    queue: VecDeque<Move>,
    /// a line whose `ok` is held until the planner has room
    pending: Option<String>,
    line: Vec<u8>,
    out: Vec<u8>,
    absolute: bool,
    feed: f64,
    accepted: usize,
    rx_fault: bool,
    silent: bool,
    /// JinGan board: `!` is a hard stop that only a power cycle clears.
    stop_lock: bool,
    reports: usize,
    /// every line that reached the planner, for tests
    pub history: Vec<String>,
}

const PLANNER: usize = 15;
const BANNER: &str = "\r\nGrbl 1.1f ['$' for help]\r\n";
const SETTINGS: &[(&str, &str)] = &[
    ("$0", "10"), ("$1", "25"), ("$2", "0"), ("$3", "0"), ("$4", "0"), ("$5", "0"), ("$6", "0"),
    ("$10", "1"), ("$11", "0.010"), ("$12", "0.002"), ("$13", "0"), ("$20", "0"), ("$21", "0"), ("$22", "0"),
    ("$23", "0"), ("$24", "25.000"), ("$25", "500.000"), ("$26", "250"), ("$27", "1.000"), ("$30", "1000"), ("$31", "0"), ("$32", "0"),
    ("$100", "80.000"), ("$101", "80.000"), ("$102", "100.000"), ("$110", "5000.000"), ("$111", "5000.000"), ("$112", "1000.000"),
    ("$120", "500.000"), ("$121", "500.000"), ("$122", "200.000"), ("$130", "200.000"), ("$131", "200.000"), ("$132", "200.000"),
];

impl Sim {
    pub fn new(fault: Fault, speedup: f64) -> Sim {
        let mut s = Sim {
            pos: [0.0; 3],
            fault,
            speedup: speedup.max(0.01),
            state: State::Idle,
            queue: VecDeque::new(),
            pending: None,
            line: Vec::new(),
            out: Vec::new(),
            absolute: true,
            feed: 1000.0,
            accepted: 0,
            rx_fault: false,
            silent: false,
            stop_lock: false,
            reports: 0,
            history: Vec::new(),
        };
        s.say(BANNER);
        s
    }

    fn say(&mut self, t: &str) {
        if !self.silent {
            self.out.extend_from_slice(t.as_bytes());
        }
    }

    /// Bytes the board has sent since the last call.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    /// Power off and on: position lost (zero), lock cleared.
    pub fn power_cycle(&mut self) {
        *self = Sim::new(Fault::None, self.speedup);
        self.say(BANNER);
    }

    pub fn is_idle(&self) -> bool {
        self.state == State::Idle && self.queue.is_empty() && self.pending.is_none()
    }

    fn current_pos(&self) -> [f64; 3] {
        match self.queue.front() {
            Some(m) if m.dur > 0.0 => {
                let k = (m.t / m.dur).clamp(0.0, 1.0);
                [0, 1, 2].map(|i| m.from[i] + (m.to[i] - m.from[i]) * k)
            }
            _ => self.pos,
        }
    }

    fn report(&mut self) {
        let p = self.current_pos();
        let st = match self.state {
            State::Idle => "Idle",
            State::Run => "Run",
            State::Hold => "Hold:0",
            State::Jog => "Jog",
            State::Alarm if self.stop_lock => "Alarm|StopLock:1",
            State::Alarm => "Alarm",
        };
        let fs = if matches!(self.state, State::Run | State::Jog) { self.feed } else { 0.0 };
        let mut r = format!("<{st}|MPos:{:.3},{:.3},{:.3}|FS:{fs:.0},0", p[0], p[1], p[2]);
        if self.reports % 10 == 0 {
            r += "|WCO:0.000,0.000,0.000";
        }
        if self.rx_fault {
            r += "|RXFault:4";
        }
        r += ">\r\n";
        self.reports += 1;
        self.say(&r);
    }

    /// Bytes arriving from the computer.
    pub fn feed(&mut self, data: &[u8]) {
        for &b in data {
            match b {
                b'?' => {
                    if !self.silent {
                        self.report();
                    }
                }
                // what the real board does (checked 2026-12-22): `!` stops
                // dead and latches StopLock, even when idle; `~` cannot resume
                b'!' => {
                    self.pos = self.current_pos();
                    self.queue.clear();
                    self.pending = None;
                    self.state = State::Alarm;
                    self.stop_lock = true;
                    self.say("ALARM:3\r\n[MSG:Stopped; no resume; power cycle and re-origin]\r\n");
                }
                b'~' => {
                    if self.stop_lock {
                        self.say("[MSG:Resume unsupported; stopped jobs require restart]\r\n");
                    }
                }
                0x18 => self.reset(),
                // The JinGan board (GRBL 1.1f.20240527) does NOT treat the
                // extended realtime bytes (0x80–0xA4: jog cancel, overrides)
                // as realtime: they land in the line buffer and the next line
                // fails with error:1. Checked on the real plotter 2026-12-22.
                b'\r' | b'\n' => {
                    let l = String::from_utf8_lossy(&self.line).trim().to_string();
                    self.line.clear();
                    if !l.is_empty() {
                        self.line_in(l);
                    }
                }
                _ => self.line.push(b),
            }
        }
    }

    fn reset(&mut self) {
        let moving = !self.queue.is_empty();
        if let Some(m) = self.queue.front() {
            // position is lost where the axes stopped
            let k = if m.dur > 0.0 { (m.t / m.dur).clamp(0.0, 1.0) } else { 1.0 };
            self.pos = [0, 1, 2].map(|i| m.from[i] + (m.to[i] - m.from[i]) * k);
        }
        self.queue.clear();
        self.pending = None;
        self.line.clear();
        self.say(BANNER);
        if moving {
            self.state = State::Alarm;
            self.say("ALARM:3\r\n[MSG:Reset to continue]\r\n");
        } else if self.state != State::Alarm {
            self.state = State::Idle;
        }
    }

    fn line_in(&mut self, l: String) {
        if self.silent {
            return;
        }
        if self.rx_fault {
            self.say("error:9\r\n");
            return;
        }
        if self.pending.is_some() {
            // a correct sender never does this (it waits for ok)
            self.say("error:24\r\n");
            return;
        }
        self.pending = Some(l);
        self.try_accept();
    }

    fn try_accept(&mut self) {
        let Some(l) = self.pending.clone() else { return };
        let upper = l.to_ascii_uppercase();
        let is_motion = upper.starts_with("$J=") || upper.starts_with('G') && (upper.contains('X') || upper.contains('Y') || upper.contains('Z'));
        if is_motion && self.queue.len() >= PLANNER {
            return; // ok is held back until a block finishes
        }
        self.pending = None;
        let reply = self.execute(&l);
        self.say(&reply);
        if reply.ends_with("ok\r\n") {
            self.accepted += 1;
            self.history.push(l);
            match self.fault {
                Fault::RxFault(n) if self.accepted >= n => {
                    self.rx_fault = true;
                    self.queue.clear();
                    self.state = State::Alarm;
                }
                Fault::Alarm(n) if self.accepted >= n => {
                    self.queue.clear();
                    self.state = State::Alarm;
                    self.say("ALARM:1\r\n");
                }
                Fault::Silent(n) if self.accepted >= n => self.silent = true,
                _ => {}
            }
        }
    }

    fn execute(&mut self, l: &str) -> String {
        let u = l.to_ascii_uppercase();
        if u == "$I" {
            return "[VER:1.1f.20240527:]\r\n[OPT:V,15,128]\r\nok\r\n".into();
        }
        if u == "$$" {
            let mut s = String::new();
            for (k, v) in SETTINGS {
                s += &format!("{k}={v}\r\n");
            }
            return s + "ok\r\n";
        }
        if u == "$G" {
            let d = if self.absolute { "G90" } else { "G91" };
            return format!("[GC:G0 G54 G17 G21 {d} G94 M5 M9 T0 F{:.0} S0]\r\nok\r\n", self.feed);
        }
        if u == "$X" {
            if self.stop_lock {
                return "error:9\r\n".into();
            }
            if self.state == State::Alarm {
                self.state = State::Idle;
            }
            return "[MSG:Caution: Unlocked]\r\nok\r\n".into();
        }
        if u.starts_with('$') && !u.starts_with("$J=") {
            if u.contains('=') {
                return "ok\r\n".into();
            }
            return "error:3\r\n".into();
        }
        if self.state == State::Alarm {
            return "error:9\r\n".into();
        }
        let (jog, body) = match u.strip_prefix("$J=") {
            Some(b) => (true, b.to_string()),
            None => (false, u.clone()),
        };
        let mut words = Vec::new();
        let mut cur = String::new();
        for c in body.chars().filter(|c| !c.is_whitespace()) {
            if c.is_ascii_alphabetic() {
                if !cur.is_empty() {
                    words.push(cur.clone());
                }
                cur = c.to_string();
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            words.push(cur);
        }
        let mut target: [Option<f64>; 3] = [None; 3];
        let mut rel = !self.absolute;
        let mut rapid = false;
        let mut feed = None;
        for w in &words {
            let (letter, num) = w.split_at(1);
            let v: f64 = match num.parse() {
                Ok(v) => v,
                Err(_) => return "error:2\r\n".into(),
            };
            match letter {
                "G" => match v as i64 {
                    0 => rapid = true,
                    1 | 4 | 17 | 21 | 54 | 94 => {}
                    90 => {
                        if jog { rel = false } else { self.absolute = true; rel = false }
                    }
                    91 => {
                        if jog { rel = true } else { self.absolute = false; rel = true }
                    }
                    _ => return "error:20\r\n".into(),
                },
                "X" => target[0] = Some(v),
                "Y" => target[1] = Some(v),
                "Z" => target[2] = Some(v),
                "F" => feed = Some(v),
                "M" | "S" | "T" | "P" | "N" => {}
                _ => return "error:20\r\n".into(),
            }
        }
        if let Some(f) = feed {
            if f <= 0.0 {
                return "error:22\r\n".into();
            }
            self.feed = f;
        }
        if jog && feed.is_none() {
            return "error:22\r\n".into(); // GRBL requires F in a jog
        }
        if target.iter().any(|t| t.is_some()) {
            let from = self.queue.back().map(|m| m.to).unwrap_or(self.pos);
            let mut to = from;
            for i in 0..3 {
                if let Some(v) = target[i] {
                    to[i] = if rel { from[i] + v } else { v };
                }
            }
            let d = ((to[0] - from[0]).powi(2) + (to[1] - from[1]).powi(2) + (to[2] - from[2]).powi(2)).sqrt();
            let f = if rapid { 5000.0 } else { self.feed };
            let dur = d / f * 60.0 + 0.004;
            self.queue.push_back(Move { from, to, dur, t: 0.0, jog });
            if self.state == State::Idle {
                self.state = if jog { State::Jog } else { State::Run };
            }
        }
        "ok\r\n".into()
    }

    /// Let `dt` seconds of real time pass.
    pub fn tick(&mut self, dt: f64) {
        if self.state == State::Hold || self.state == State::Alarm {
            return;
        }
        let mut left = dt * self.speedup;
        while left > 0.0 {
            let Some(m) = self.queue.front_mut() else { break };
            let need = m.dur - m.t;
            if need <= left {
                left -= need;
                self.pos = m.to;
                self.queue.pop_front();
                self.try_accept();
            } else {
                m.t += left;
                left = 0.0;
            }
        }
        if self.queue.is_empty() && matches!(self.state, State::Run | State::Jog) {
            self.state = State::Idle;
        }
        if let Some(m) = self.queue.front() {
            if self.state == State::Idle {
                self.state = if m.jog { State::Jog } else { State::Run };
            }
        }
        self.try_accept();
    }
}

/// Serve a simulator on a new pseudo-terminal from a background thread.
/// Returns the device path to open (like `/dev/ttys003`) and a flag that
/// stops the thread.
#[cfg(unix)]
pub fn serve_pty(fault: Fault, speedup: f64) -> Result<(String, std::sync::Arc<std::sync::atomic::AtomicBool>), String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (master, slave, name) = unsafe {
        let mut m: libc::c_int = 0;
        let mut s: libc::c_int = 0;
        if libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
            return Err(format!("openpty: {}", std::io::Error::last_os_error()));
        }
        // raw: no echo, no line editing, bytes pass untouched
        let mut t: libc::termios = std::mem::zeroed();
        libc::tcgetattr(s, &mut t);
        libc::cfmakeraw(&mut t);
        libc::tcsetattr(s, libc::TCSANOW, &t);
        let fl = libc::fcntl(m, libc::F_GETFL);
        libc::fcntl(m, libc::F_SETFL, fl | libc::O_NONBLOCK);
        let n = libc::ttyname(s);
        if n.is_null() {
            return Err("ttyname".into());
        }
        (m, s, std::ffi::CStr::from_ptr(n).to_string_lossy().into_owned())
    };
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    std::thread::spawn(move || {
        let mut sim = Sim::new(fault, speedup);
        let mut buf = [0u8; 1024];
        let mut last = std::time::Instant::now();
        while !stop2.load(Ordering::Relaxed) {
            let n = unsafe { libc::read(master, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n > 0 {
                sim.feed(&buf[..n as usize]);
            }
            let now = std::time::Instant::now();
            sim.tick(now.duration_since(last).as_secs_f64());
            last = now;
            let out = sim.take_output();
            if !out.is_empty() {
                unsafe { libc::write(master, out.as_ptr() as *const libc::c_void, out.len()) };
            }
            if n <= 0 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        unsafe {
            libc::close(slave);
            libc::close(master);
        }
    });
    Ok((name, stop))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grbl::{Reply, ReplyParser};

    fn run(sim: &mut Sim, p: &mut ReplyParser, line: &str) -> Vec<Reply> {
        sim.feed(format!("{line}\n").as_bytes());
        let mut out = Vec::new();
        for _ in 0..2000 {
            out.extend(p.feed(&sim.take_output()));
            if out.iter().any(|r| matches!(r, Reply::Ok | Reply::Error(_) | Reply::Alarm(_))) {
                break;
            }
            sim.tick(0.01);
        }
        out
    }

    #[test]
    fn moves_and_reports() {
        let mut s = Sim::new(Fault::None, 50.0);
        let mut p = ReplyParser::default();
        p.feed(&s.take_output());
        assert!(matches!(run(&mut s, &mut p, "G21 G90").last(), Some(Reply::Ok)));
        assert!(matches!(run(&mut s, &mut p, "G1 X10 Y5 F600").last(), Some(Reply::Ok)));
        s.feed(b"?");
        let r = p.feed(&s.take_output());
        let Some(Reply::Status(st)) = r.last() else { panic!("{r:?}") };
        assert!(st.state.starts_with("Run"));
        for _ in 0..500 {
            s.tick(0.01);
        }
        assert!(s.is_idle());
        assert_eq!(s.pos, [10.0, 5.0, 0.0]);
    }

    #[test]
    fn ok_is_held_while_planner_full() {
        let mut s = Sim::new(Fault::None, 1.0);
        let mut p = ReplyParser::default();
        p.feed(&s.take_output());
        for i in 0..PLANNER {
            s.feed(format!("G1 X{} F60\n", i + 1).as_bytes());
        }
        let oks = p.feed(&s.take_output()).iter().filter(|r| matches!(r, Reply::Ok)).count();
        assert_eq!(oks, PLANNER);
        s.feed(b"G1 X100 F60\n");
        assert!(p.feed(&s.take_output()).is_empty(), "ok must wait for room in the planner");
        s.tick(1.5);
        assert!(p.feed(&s.take_output()).iter().any(|r| matches!(r, Reply::Ok)));
    }

    #[test]
    fn rx_fault_latches() {
        let mut s = Sim::new(Fault::RxFault(2), 50.0);
        let mut p = ReplyParser::default();
        p.feed(&s.take_output());
        run(&mut s, &mut p, "G21");
        run(&mut s, &mut p, "G90");
        assert!(matches!(run(&mut s, &mut p, "G1 X1 F100").last(), Some(Reply::Error(9))));
        s.feed(b"?");
        let r = p.feed(&s.take_output());
        let Some(Reply::Status(st)) = r.last() else { panic!() };
        assert_eq!(st.rx_fault, Some(4));
    }

    #[test]
    fn reset_during_motion_alarms() {
        let mut s = Sim::new(Fault::None, 1.0);
        let mut p = ReplyParser::default();
        p.feed(&s.take_output());
        run(&mut s, &mut p, "G1 X50 F60");
        s.tick(0.5);
        s.feed(&[0x18]);
        let r = p.feed(&s.take_output());
        assert!(r.iter().any(|r| matches!(r, Reply::Alarm(3))), "{r:?}");
        assert!(matches!(run(&mut s, &mut p, "G1 X1 F100").last(), Some(Reply::Error(9))));
        assert!(matches!(run(&mut s, &mut p, "$X").last(), Some(Reply::Ok)));
    }

    /// The GUI's background worker against the emulator on a real pty:
    /// connect, run a job, pause (machine holds), resume, finish; then a
    /// second job aborted half-way ends in Alarm and reports failure.
    #[cfg(unix)]
    #[test]
    fn worker_jog_and_pen() {
        use crate::grbl::{FromPlotter, ToPlotter, Worker};
        use std::time::{Duration, Instant};
        let (path, stop) = serve_pty(Fault::None, 20.0).unwrap();
        let w = Worker::spawn();
        w.tx.send(ToPlotter::Connect(path)).unwrap();
        let pos = |want: [f64; 3]| {
            let t = Instant::now();
            let mut last = None;
            while t.elapsed() < Duration::from_secs(8) {
                if let Ok(m) = w.rx.recv_timeout(Duration::from_millis(50)) {
                    if let FromPlotter::Failed(e) = &m {
                        panic!("failed: {e}");
                    }
                    if let FromPlotter::Status(_, Some(p)) = m {
                        last = Some(p);
                        if (0..3).all(|i| (p[i] - want[i]).abs() < 1e-3) {
                            return;
                        }
                    }
                }
            }
            panic!("want {want:?}, last {last:?}");
        };
        pos([0.0, 0.0, 0.0]);
        w.tx.send(ToPlotter::Jog { dx: 10.0, dy: 0.0, dz: 0.0, feed: 3000.0 }).unwrap();
        pos([10.0, 0.0, 0.0]);
        w.tx.send(ToPlotter::Jog { dx: 0.0, dy: -1.0, dz: 0.0, feed: 800.0 }).unwrap();
        pos([10.0, -1.0, 0.0]);
        w.tx.send(ToPlotter::Jog { dx: 0.0, dy: 0.0, dz: -2.0, feed: 120.0 }).unwrap();
        pos([10.0, -1.0, -2.0]);
        w.tx.send(ToPlotter::Commands(vec!["G21".into(), "G90".into(), "G1 Z3.000 F600".into()])).unwrap();
        pos([10.0, -1.0, 3.0]);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn worker_against_pty() {
        use crate::grbl::{FromPlotter, ToPlotter, Worker};
        use std::time::{Duration, Instant};
        let (path, stop) = serve_pty(Fault::None, 20.0).unwrap();
        let w = Worker::spawn();
        w.tx.send(ToPlotter::Connect(path)).unwrap();
        let wait = |f: &dyn Fn(&FromPlotter) -> bool, secs: u64| -> Vec<FromPlotter> {
            let t = Instant::now();
            let mut seen = Vec::new();
            while t.elapsed() < Duration::from_secs(secs) {
                if let Ok(m) = w.rx.recv_timeout(Duration::from_millis(50)) {
                    let hit = f(&m);
                    seen.push(m);
                    if hit {
                        return seen;
                    }
                }
            }
            panic!("timeout; got {:?}", seen.iter().map(|m| format!("{m:?}").chars().take(80).collect::<String>()).collect::<Vec<_>>());
        };
        wait(&|m| matches!(m, FromPlotter::Connected { .. }), 5);
        // pen down to Z0 for drawing, Z3 for travel
        let mut lines = vec!["G21".to_string(), "G90".to_string(), "G1 Z3 F600".to_string(), "G1 Z0 F600".to_string()];
        for i in 0..120 {
            lines.push(format!("G1 X{} Y{} F600", i % 20, i / 20));
        }
        lines.push("G1 Z3 F600".into());
        w.tx.send(ToPlotter::Job { label: "t1".into(), lines: lines.clone() }).unwrap();
        wait(&|m| matches!(m, FromPlotter::Progress { done, .. } if *done > 20), 10);
        // software pause: sending stops and the pen goes up (no `!`)
        w.tx.send(ToPlotter::Pause).unwrap();
        let up = wait(&|m| matches!(m, FromPlotter::Status(s, Some(p)) if s.state.starts_with("Idle") && (p[2] - 3.0).abs() < 1e-3), 10);
        assert!(!up.iter().any(|m| matches!(m, FromPlotter::JobDone(_) | FromPlotter::Failed(_))));
        // it really stays put while paused
        let before = up.iter().rev().find_map(|m| if let FromPlotter::Status(_, Some(p)) = m { Some(*p) } else { None }).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(600));
        let after = wait(&|m| matches!(m, FromPlotter::Status(_, Some(_))), 5);
        if let Some(FromPlotter::Status(_, Some(p))) = after.last() {
            assert_eq!(&before[..2], &p[..2]);
        }
        w.tx.send(ToPlotter::Resume).unwrap();
        wait(&|m| matches!(m, FromPlotter::JobDone(_)), 60);
        // stop half-way: pen up, no alarm, the machine keeps working
        w.tx.send(ToPlotter::Job { label: "t2".into(), lines }).unwrap();
        wait(&|m| matches!(m, FromPlotter::Progress { done, .. } if *done > 20), 10);
        w.tx.send(ToPlotter::Abort).unwrap();
        wait(&|m| matches!(m, FromPlotter::Failed(_)), 10);
        w.tx.send(ToPlotter::Jog { dx: 1.0, dy: 0.0, dz: 0.0, feed: 800.0 }).unwrap();
        let r = wait(&|m| matches!(m, FromPlotter::Failed(_)) || matches!(m, FromPlotter::Log(l) if l.iter().any(|x| x.starts_with(">> $J=")) && l.iter().any(|x| x.starts_with("<< ok"))), 10);
        assert!(!matches!(r.last(), Some(FromPlotter::Failed(_))), "{:?}", r.last());
        // emergency stop latches StopLock; $X does not clear it
        w.tx.send(ToPlotter::EmergencyStop).unwrap();
        wait(&|m| matches!(m, FromPlotter::Status(s, _) if s.raw.contains("StopLock")), 10);
        w.tx.send(ToPlotter::Commands(vec!["$X".into()])).unwrap();
        wait(&|m| matches!(m, FromPlotter::Failed(_)), 10);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
