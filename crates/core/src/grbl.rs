//! GRBL 1.1 link for the JinGan/Jinqian plotter (CH340, 115200 8N1, no flow control).
//!
//! Protocol choices follow the stock JinGan client:
//! * one ordinary command in flight, wait for `ok` / `error:n`;
//! * `?` (single byte, no newline) for status;
//! * completion = two fresh `Idle` reports;
//! * on Alarm, non-zero RXFault, timeout or lost link — stop sending, keep the
//!   raw bytes in the log. A command is never re-sent automatically after a
//!   timeout (it could move twice).

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

pub const CH340_VID: u16 = 0x1a86;
pub const CH340_PID: u16 = 0x7523;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Status {
    pub state: String,
    pub mpos: Option<[f64; 3]>,
    pub wpos: Option<[f64; 3]>,
    pub wco: Option<[f64; 3]>,
    pub rx_fault: Option<i64>,
    pub raw: String,
}

impl Status {
    /// Work position, derived from MPos − WCO when the report has only MPos.
    pub fn work(&self, last_wco: Option<[f64; 3]>) -> Option<[f64; 3]> {
        if let Some(w) = self.wpos {
            return Some(w);
        }
        let m = self.mpos?;
        let o = self.wco.or(last_wco).unwrap_or([0.0; 3]);
        Some([m[0] - o[0], m[1] - o[1], m[2] - o[2]])
    }
}

fn xyz(s: &str) -> Option<[f64; 3]> {
    let v: Vec<f64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    if v.len() >= 2 {
        Some([v[0], v[1], *v.get(2).unwrap_or(&0.0)])
    } else {
        None
    }
}

pub fn parse_status(raw: &str) -> Status {
    let inner = raw.trim().trim_start_matches('<').trim_end_matches('>');
    let mut st = Status { raw: raw.to_string(), ..Default::default() };
    for (i, f) in inner.split('|').enumerate() {
        if i == 0 {
            st.state = f.to_string();
            continue;
        }
        if let Some((k, v)) = f.split_once(':') {
            match k {
                "MPos" => st.mpos = xyz(v),
                "WPos" => st.wpos = xyz(v),
                "WCO" => st.wco = xyz(v),
                "RXFault" => st.rx_fault = v.trim().parse().ok(),
                _ => {}
            }
        }
    }
    st
}

#[derive(Clone, Debug)]
pub enum Reply {
    Ok,
    Error(i32),
    Alarm(i32),
    Status(Status),
    Banner(String),
    Other(String),
}

/// Splits the incoming byte stream into replies. Handles CRLF/CR/LF and
/// `<…>` reports that arrive without a terminator; skips garbage bytes.
#[derive(Default)]
pub struct ReplyParser {
    buf: Vec<u8>,
}

impl ReplyParser {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Reply> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            // a complete status report?
            if let Some(lt) = self.buf.iter().position(|&b| b == b'<') {
                let nl = self.buf.iter().position(|&b| b == b'\n' || b == b'\r');
                if nl.map(|n| n > lt).unwrap_or(true) {
                    if let Some(gt) = self.buf[lt..].iter().position(|&b| b == b'>') {
                        // any text before '<' is a separate (garbage) fragment
                        let pre = String::from_utf8_lossy(&self.buf[..lt]).trim().to_string();
                        if !pre.is_empty() {
                            out.push(classify(&pre));
                        }
                        let rep = String::from_utf8_lossy(&self.buf[lt..lt + gt + 1]).to_string();
                        self.buf.drain(..lt + gt + 1);
                        out.push(Reply::Status(parse_status(&rep)));
                        continue;
                    } else if nl.is_none() {
                        break; // wait for the rest of the report
                    }
                }
            }
            let Some(nl) = self.buf.iter().position(|&b| b == b'\n' || b == b'\r') else { break };
            let line = String::from_utf8_lossy(&self.buf[..nl]).trim().to_string();
            self.buf.drain(..nl + 1);
            if !line.is_empty() {
                out.push(classify(&line));
            }
        }
        out
    }
}

fn classify(line: &str) -> Reply {
    let l = line.trim_matches(|c: char| !c.is_ascii_graphic() && c != ' ');
    if l == "ok" {
        Reply::Ok
    } else if let Some(n) = l.strip_prefix("error:") {
        Reply::Error(n.trim().parse().unwrap_or(-1))
    } else if let Some(n) = l.strip_prefix("ALARM:") {
        Reply::Alarm(n.trim().parse().unwrap_or(-1))
    } else if let Some(k) = l.find("Grbl") {
        Reply::Banner(l[k..].to_string())
    } else {
        Reply::Other(l.to_string())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PortInfo {
    pub path: String,
    pub desc: String,
    pub is_ch340: bool,
}

/// List serial ports; on macOS prefer the callout `/dev/cu.*` devices.
pub fn list_ports() -> Vec<PortInfo> {
    let mut v: Vec<PortInfo> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.port_name.contains("/tty."))
        .map(|p| {
            let (desc, ch) = match &p.port_type {
                serialport::SerialPortType::UsbPort(u) => (
                    format!(
                        "USB {:04x}:{:04x} {} {}",
                        u.vid,
                        u.pid,
                        u.manufacturer.clone().unwrap_or_default(),
                        u.product.clone().unwrap_or_default()
                    ),
                    u.vid == CH340_VID && u.pid == CH340_PID,
                ),
                other => (format!("{other:?}"), false),
            };
            PortInfo { path: p.port_name, desc, is_ch340: ch || false }
        })
        .collect();
    v.sort_by_key(|p| !p.is_ch340);
    v
}

/// What the link needs from a port: bytes in and out, reads that time out.
pub trait Wire: std::io::Read + std::io::Write + Send {}
impl<T: std::io::Read + std::io::Write + Send> Wire for T {}

/// A pseudo-terminal (the `handplot sim` emulator). Real serial settings
/// (baud via IOSSIOSPEED) do not apply to it, so it is opened as a plain
/// file and reads wait with poll().
#[cfg(unix)]
struct PtyWire {
    f: std::fs::File,
    timeout_ms: i32,
}

#[cfg(unix)]
impl std::io::Read for PtyWire {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd;
        let mut pfd = libc::pollfd { fd: self.f.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let r = unsafe { libc::poll(&mut pfd, 1, self.timeout_ms) };
        if r < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if r == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"));
        }
        self.f.read(buf)
    }
}

#[cfg(unix)]
impl std::io::Write for PtyWire {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.f.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.f.flush()
    }
}

fn open_wire(path: &str) -> Result<Box<dyn Wire>, LinkError> {
    let res = serialport::new(path, 115_200)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .flow_control(serialport::FlowControl::None)
        .timeout(Duration::from_millis(30))
        .open();
    match res {
        Ok(mut port) => {
            let _ = port.write_data_terminal_ready(false);
            let _ = port.write_request_to_send(false);
            Ok(Box::new(port))
        }
        #[cfg(unix)]
        Err(e) if path.starts_with("/dev/ttys") || path.starts_with("/dev/pts/") => {
            // a pseudo-terminal: the emulator
            let f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e2| LinkError::Io(format!("{e}; {e2}")))?;
            Ok(Box::new(PtyWire { f, timeout_ms: 30 }))
        }
        Err(e) => Err(LinkError::Io(e.to_string())),
    }
}

pub struct Link {
    port: Box<dyn Wire>,
    parser: ReplyParser,
    /// replies that arrived in the same read as an earlier `ok` and have not
    /// been looked at yet (an ALARM right after ok must not get lost)
    backlog: std::collections::VecDeque<Reply>,
    pub log: Vec<String>,
    /// Motors kept energised (`$1=255`) — only while the program works.
    pub holding: bool,
    /// Work Z of the spring rest (pen fully up) position.
    pub z_rest: Option<f64>,
    pub last_status: Option<Status>,
    pub last_wco: Option<[f64; 3]>,
    pub banner: Option<String>,
}

#[derive(Debug, Clone)]
pub enum LinkError {
    Io(String),
    Timeout(String),
    Error(i32, String),
    Alarm(String),
    RxFault(i64, String),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::Io(s) => write!(f, "Ошибка порта: {s}"),
            LinkError::Timeout(s) => write!(f, "Нет ответа от плоттера на «{s}». Отправка остановлена; команду не повторяю, чтобы не выполнить движение дважды."),
            LinkError::Error(n, s) => write!(f, "Плоттер ответил error:{n} на «{s}» — {}", grbl_error_text(*n)),
            LinkError::Alarm(s) => write!(f, "Плоттер в аварии (Alarm): {s}. Проверьте кабель; при RXFault выключите питание до погасания индикатора."),
            LinkError::RxFault(n, s) => write!(f, "RXFault:{n} — плата заблокировала приём команд ({s}). Проверьте кабель, выключите и включите питание, заново выставьте ноль."),
        }
    }
}

impl Link {
    pub fn open(path: &str) -> Result<Link, LinkError> {
        let port = open_wire(path)?;
        let mut l = Link { port, parser: ReplyParser::default(), backlog: Default::default(), log: Vec::new(), last_status: None, last_wco: None, banner: None, holding: false, z_rest: None };
        // let the controller print its start-up messages
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1500) {
            l.pump()?;
        }
        Ok(l)
    }

    fn logline(&mut self, s: String) {
        self.log.push(s);
        if self.log.len() > 4000 {
            self.log.drain(..1000);
        }
    }

    /// Read whatever arrived; returns parsed replies (status reports are also cached).
    pub fn pump(&mut self) -> Result<Vec<Reply>, LinkError> {
        let mut buf = [0u8; 512];
        let mut replies = Vec::new();
        loop {
            match self.port.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let raw = String::from_utf8_lossy(&buf[..n]).replace('\r', "\\r").replace('\n', "\\n");
                    self.logline(format!("<< {raw}"));
                    replies.extend(self.parser.feed(&buf[..n]));
                    if n < buf.len() {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => break,
                Err(e) => return Err(LinkError::Io(e.to_string())),
            }
        }
        for r in &replies {
            match r {
                Reply::Status(s) => {
                    if s.wco.is_some() {
                        self.last_wco = s.wco;
                    }
                    self.last_status = Some(s.clone());
                }
                Reply::Banner(b) => self.banner = Some(b.clone()),
                _ => {}
            }
        }
        Ok(replies)
    }

    pub fn realtime(&mut self, b: u8) -> Result<(), LinkError> {
        if b >= 0x80 {
            // see grbl_sim.rs: this board corrupts the next line with them
            return Err(LinkError::Io(format!("байт 0x{b:02x} эта прошивка не понимает — не отправлен")));
        }
        self.logline(format!(">> 0x{b:02x}"));
        self.port.write_all(&[b]).map_err(|e| LinkError::Io(e.to_string()))?;
        self.port.flush().map_err(|e| LinkError::Io(e.to_string()))
    }

    /// Ask for status and wait for a fresh report; Alarm / RXFault are errors.
    pub fn status(&mut self, timeout: Duration) -> Result<Status, LinkError> {
        let s = self.status_raw(timeout)?;
        check_status(&s)?;
        Ok(s)
    }

    /// Fresh status report as it is, Alarm included (for display).
    pub fn status_raw(&mut self, timeout: Duration) -> Result<Status, LinkError> {
        self.realtime(b'?')?;
        let t = Instant::now();
        while t.elapsed() < timeout {
            let got = self.pump()?;
            let mut found = None;
            for r in got {
                match r {
                    Reply::Status(s) if found.is_none() => found = Some(s),
                    Reply::Status(_) => {}
                    other => self.backlog.push_back(other),
                }
            }
            if let Some(s) = found {
                return Ok(s);
            }
        }
        Err(LinkError::Timeout("?".into()))
    }

    /// Send one line and wait for ok / error. Returns any extra text lines
    /// that came before `ok` (answers to `$$`, `$I`, `$G`).
    pub fn command(&mut self, line: &str, timeout: Duration) -> Result<Vec<String>, LinkError> {
        // `$` system commands ($X unlock, $$, $I, $G…) are exactly what one
        // sends while in Alarm, so the alarm state must not block them
        let sys = line.starts_with('$') && !line.starts_with("$J=");
        // anything left over from before (e.g. ALARM after the last ok)
        while let Some(r) = self.backlog.pop_front() {
            match r {
                Reply::Alarm(n) if !sys => return Err(LinkError::Alarm(format!("ALARM:{n}"))),
                Reply::Status(s) if !sys => check_status(&s)?,
                _ => {}
            }
        }
        self.logline(format!(">> {line}"));
        self.port.write_all(line.as_bytes()).map_err(|e| LinkError::Io(e.to_string()))?;
        self.port.write_all(b"\n").map_err(|e| LinkError::Io(e.to_string()))?;
        let t = Instant::now();
        let mut extra = Vec::new();
        while t.elapsed() < timeout {
            let got = self.pump()?;
            self.backlog.extend(got);
            while let Some(r) = self.backlog.pop_front() {
                match r {
                    Reply::Ok => return Ok(extra),
                    Reply::Error(n) => return Err(self.explain_error(n, line)),
                    Reply::Alarm(_) if sys => {}
                    Reply::Alarm(n) => return Err(LinkError::Alarm(format!("ALARM:{n}"))),
                    Reply::Status(_) if sys => {}
                    Reply::Status(s) => check_status(&s)?,
                    Reply::Other(o) => extra.push(o),
                    Reply::Banner(b) => extra.push(b),
                }
            }
        }
        Err(LinkError::Timeout(line.into()))
    }

    /// error:9 means "locked": ask the board why (RXFault or Alarm), so the
    /// message tells the user what to do.
    fn explain_error(&mut self, n: i32, line: &str) -> LinkError {
        if n == 9 {
            if let Err(e) = self.status(Duration::from_millis(800)) {
                return e;
            }
        }
        LinkError::Error(n, line.into())
    }

    /// Keep the motors energised from now on (`$1=255`). Needed while
    /// working: on the JinGan plotter a released Z motor lets the spring pull
    /// the pen up and the Z count goes wrong.
    pub fn ensure_hold(&mut self) -> Result<(), LinkError> {
        if !self.holding {
            self.command("$1=255", Duration::from_secs(5))?;
            self.holding = true;
        }
        Ok(())
    }

    /// Pen to the rest (top) position, then release the motors (`$1=25` and
    /// a one-step nudge so the board switches them off). The Z there becomes
    /// the new rest. Returns it.
    pub fn release(&mut self) -> Result<f64, LinkError> {
        if self.holding {
            if let Some(z) = self.z_rest {
                self.command(&format!("G90 G1 Z{z:.3} F400"), Duration::from_secs(30))?;
            }
        }
        self.command("$1=25", Duration::from_secs(5))?;
        self.command("$J=G21G91X0.0125F100", Duration::from_secs(5))?;
        self.command("$J=G21G91X-0.0125F100", Duration::from_secs(5))?;
        let s = self.wait_idle(Duration::from_secs(60), |_| {})?;
        self.holding = false;
        std::thread::sleep(Duration::from_millis(150)); // spring settles
        let z = s.work(self.last_wco).map(|w| w[2]).unwrap_or(0.0);
        self.z_rest = Some(z);
        Ok(z)
    }

    /// Wait until the machine reports Idle twice in a row (motion finished).
    pub fn wait_idle(&mut self, timeout: Duration, mut tick: impl FnMut(&Status)) -> Result<Status, LinkError> {
        let t = Instant::now();
        let mut idles = 0;
        while t.elapsed() < timeout {
            let s = self.status(Duration::from_millis(1000))?;
            tick(&s);
            if s.state.starts_with("Idle") {
                idles += 1;
                if idles >= 2 {
                    return Ok(s);
                }
            } else {
                idles = 0;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        Err(LinkError::Timeout("ожидание Idle".into()))
    }
}

/// GRBL 1.1 error codes in plain words (the ones a user can actually meet).
pub fn grbl_error_text(n: i32) -> &'static str {
    match n {
        1 => "команда искажена (не начинается с буквы)",
        2 => "неверное число в команде",
        3 => "неизвестная $-команда",
        8 => "команда работает только в состоянии Idle — дождитесь остановки",
        9 => "плоттер заблокирован (Alarm) — нажмите «Снять блокировку»",
        10 => "программные ограничители включены без поиска нуля",
        15 => "сдвиг выходит за пределы хода станка",
        16 => "неверная команда сдвига (нужна скорость F)",
        20 | 21 | 22 | 23 | 24 | 25 | 26 | 27 | 28 | 29 => "плоттер не принял команду G-code",
        33 => "дуга задана неверно",
        _ => "неизвестная ошибка, см. журнал обмена",
    }
}

fn check_status(s: &Status) -> Result<(), LinkError> {
    if let Some(f) = s.rx_fault {
        if f != 0 {
            return Err(LinkError::RxFault(f, s.raw.clone()));
        }
    }
    if s.state.starts_with("Alarm") {
        return Err(LinkError::Alarm(s.raw.clone()));
    }
    Ok(())
}

// ───────────────────────── background worker for the GUI ─────────────────────────

#[derive(Debug, Clone)]
pub enum ToPlotter {
    Connect(String),
    Disconnect,
    /// One-off commands (settings queries, pen moves) — each waits for ok.
    Commands(Vec<String>),
    /// GRBL jog (`$J=`). No 0x85 jog-cancel: the JinGan firmware puts that
    /// byte into the next line (→ error:1), so jogs simply queue up.
    Jog { dx: f64, dy: f64, dz: f64, feed: f64 },
    /// A drawing job; `label` is shown in the progress bar.
    Job { label: String, lines: Vec<String> },
    /// Software pause: stop sending, lift the pen. (On the JinGan board `!`
    /// is not a feed hold but a hard stop that needs a power cycle.)
    Pause,
    /// Pen back down where it was, continue sending.
    Resume,
    /// Stop sending, lift the pen, end the job. The machine stays usable.
    Abort,
    /// Pen up to the rest position, motors off (quiet; carriage movable by hand).
    Release,
    /// Real-time `!`: instant stop. On this board it latches
    /// `Alarm|StopLock` — only a power cycle clears it.
    EmergencyStop,
}

#[derive(Debug, Clone)]
pub enum FromPlotter {
    Connected { banner: Option<String> },
    Disconnected,
    Status(Status, Option<[f64; 3]>),
    Reply(String),
    Progress { done: usize, total: usize, last_comment: Option<String> },
    JobDone(String),
    Failed(String),
    Log(Vec<String>),
    /// Motors released; the pen is at the rest (top) position, work Z given.
    Released(f64),
}

/// Does this command move the machine?
fn moves(c: &str) -> bool {
    let u = c.trim().to_ascii_uppercase();
    u.starts_with("$J=") || u.contains("G0") || u.contains("G1") || u.contains("G2") || u.contains("G3") || u.contains('X') && !u.starts_with('$') || u.contains('Z') && !u.starts_with('$')
}

pub struct Worker {
    pub tx: Sender<ToPlotter>,
    pub rx: Receiver<FromPlotter>,
}

impl Worker {
    pub fn spawn() -> Worker {
        let (tx, wrx) = channel::<ToPlotter>();
        let (wtx, rx) = channel::<FromPlotter>();
        std::thread::spawn(move || worker_loop(wrx, wtx));
        Worker { tx, rx }
    }
}

fn worker_loop(rx: Receiver<ToPlotter>, tx: Sender<FromPlotter>) {
    let mut link: Option<Link> = None;
    let mut last_poll = Instant::now();
    let short = Duration::from_secs(5);
    let flush_log = |l: &mut Link, tx: &Sender<FromPlotter>| {
        if !l.log.is_empty() {
            let _ = tx.send(FromPlotter::Log(std::mem::take(&mut l.log)));
        }
    };
    loop {
        let msg = match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(m) => Some(m),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            Err(_) => return,
        };
        match msg {
            Some(ToPlotter::Connect(path)) => match Link::open(&path) {
                Ok(mut l) => {
                    let banner = l.banner.clone();
                    let _ = tx.send(FromPlotter::Connected { banner });
                    match l.status(Duration::from_millis(1500)) {
                        Ok(s) => {
                            let _ = tx.send(FromPlotter::Status(s.clone(), s.work(l.last_wco)));
                        }
                        Err(e) => {
                            let _ = tx.send(FromPlotter::Failed(e.to_string()));
                        }
                    }
                    // start from a known state: pen up on its spring, motors off
                    if let Ok(z) = l.release() {
                        let _ = tx.send(FromPlotter::Released(z));
                    }
                    flush_log(&mut l, &tx);
                    link = Some(l);
                }
                Err(e) => {
                    let _ = tx.send(FromPlotter::Failed(e.to_string()));
                }
            },
            Some(ToPlotter::Disconnect) => {
                if let Some(l) = link.as_mut() {
                    let _ = l.release();
                }
                link = None;
                let _ = tx.send(FromPlotter::Disconnected);
            }
            Some(other) => {
                let Some(l) = link.as_mut() else {
                    let _ = tx.send(FromPlotter::Failed("Плоттер не подключён".into()));
                    continue;
                };
                let res = match other {
                    ToPlotter::Commands(cmds) => {
                        let mut r = Ok(());
                        if cmds.iter().any(|c| moves(c)) {
                            r = l.ensure_hold();
                        }
                        for c in cmds.into_iter().take_while(|_| r.is_ok()) {
                            match l.command(&c, short) {
                                Ok(extra) => {
                                    for e in extra {
                                        let _ = tx.send(FromPlotter::Reply(e));
                                    }
                                }
                                Err(e) => {
                                    r = Err(e);
                                    break;
                                }
                            }
                        }
                        r
                    }
                    ToPlotter::Jog { dx, dy, dz, feed } => {
                        let mut c = String::from("$J=G21G91");
                        if dx != 0.0 {
                            c += &format!("X{dx:.3}");
                        }
                        if dy != 0.0 {
                            c += &format!("Y{dy:.3}");
                        }
                        if dz != 0.0 {
                            c += &format!("Z{dz:.3}");
                        }
                        c += &format!("F{feed:.0}");
                        l.ensure_hold().and_then(|_| l.command(&c, short).map(|_| ()))
                    }
                    ToPlotter::Job { label, lines } => l.ensure_hold().and_then(|_| run_job(l, &rx, &tx, &label, &lines)),
                    ToPlotter::Release => l.release().map(|z| {
                        let _ = tx.send(FromPlotter::Released(z));
                    }),
                    // outside a job there is nothing to pause or abort
                    ToPlotter::Pause | ToPlotter::Resume | ToPlotter::Abort => Ok(()),
                    ToPlotter::EmergencyStop => l.realtime(b'!'),
                    ToPlotter::Connect(_) | ToPlotter::Disconnect => Ok(()),
                };
                if let Err(e) = res {
                    let _ = tx.send(FromPlotter::Failed(e.to_string()));
                }
                flush_log(l, &tx);
            }
            None => {}
        }
        if let Some(l) = link.as_mut() {
            if last_poll.elapsed() > Duration::from_millis(400) {
                last_poll = Instant::now();
                // display only: an Alarm shows in the status line, it is not
                // re-reported as a failure every poll
                match l.status_raw(Duration::from_millis(800)) {
                    Ok(s) => {
                        l.backlog.retain(|r| !matches!(r, Reply::Alarm(_)));
                        let _ = tx.send(FromPlotter::Status(s.clone(), s.work(l.last_wco)));
                    }
                    Err(e) => {
                        let _ = tx.send(FromPlotter::Failed(e.to_string()));
                        if matches!(e, LinkError::Io(_)) {
                            link = None;
                            let _ = tx.send(FromPlotter::Disconnected);
                        }
                    }
                }
                if let Some(l) = link.as_mut() {
                    flush_log(l, &tx);
                }
            }
        }
    }
}

/// Z value a G-code line moves to, if any.
fn z_of(line: &str) -> Option<f64> {
    let u = line.to_ascii_uppercase();
    let i = u.find('Z')?;
    let num: String = u[i + 1..].chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    num.parse().ok()
}

fn run_job(l: &mut Link, rx: &Receiver<ToPlotter>, tx: &Sender<FromPlotter>, label: &str, lines: &[String]) -> Result<(), LinkError> {
    let total = lines.iter().filter(|x| !x.trim().is_empty() && !x.starts_with(';')).count();
    // pen-up height = highest Z in the job; current Z = last Z sent
    // every job starts by lifting the pen: its first Z is the pen-up height
    // (on the JinGan plotter "up" is −Z, so no max/min guessing)
    let z_safe = lines.iter().filter(|x| !x.starts_with(';')).find_map(|x| z_of(x)).unwrap_or(f64::NAN);
    let mut z_now: Option<f64> = None;
    let lift = |l: &mut Link| -> Result<(), LinkError> {
        if z_safe.is_finite() {
            l.command(&format!("G90 G1 Z{z_safe:.3} F400"), Duration::from_secs(30))?;
        }
        Ok(())
    };
    let mut done = 0;
    let mut last_comment = None;
    let mut last_report = Instant::now();
    let mut paused = false;
    let mut last_status_poll = Instant::now();
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with(';') {
            last_comment = Some(line.trim_start_matches(';').trim().to_string());
            continue;
        }
        // control messages between lines
        loop {
            match rx.try_recv() {
                Ok(ToPlotter::Pause) if !paused => {
                    // the planner finishes its few queued moves, then the pen goes up
                    lift(l)?;
                    paused = true;
                }
                Ok(ToPlotter::Resume) if paused => {
                    if let Some(z) = z_now {
                        l.command(&format!("G90 G1 Z{z:.3} F150"), Duration::from_secs(30))?;
                    }
                    paused = false;
                }
                Ok(ToPlotter::Abort) => {
                    lift(l)?;
                    let _ = l.wait_idle(Duration::from_secs(60), |s| {
                        let _ = tx.send(FromPlotter::Status(s.clone(), None));
                    });
                    let _ = tx.send(FromPlotter::Failed(format!(
                        "«{label}» остановлено на {done}/{total}, перо поднято. Привязка сохранена — можно продолжить с последнего штриха."
                    )));
                    return Ok(());
                }
                Ok(ToPlotter::EmergencyStop) => {
                    l.realtime(b'!')?;
                    let _ = tx.send(FromPlotter::Failed(format!(
                        "Аварийный стоп на {done}/{total}. Выключите питание плоттера до погасания индикатора, включите, подключитесь заново и сделайте привязку."
                    )));
                    return Ok(());
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
            if !paused {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            let s = l.status(Duration::from_millis(800))?;
            let _ = tx.send(FromPlotter::Status(s.clone(), s.work(l.last_wco)));
        }
        // `ok` comes when the planner accepted the block; a full planner can
        // take a while, so the timeout is generous.
        l.command(line, Duration::from_secs(30))?;
        if let Some(z) = z_of(line) {
            z_now = Some(z);
        }
        done += 1;
        if last_status_poll.elapsed() > Duration::from_millis(500) {
            last_status_poll = Instant::now();
            let s = l.status(Duration::from_millis(1000))?;
            let _ = tx.send(FromPlotter::Status(s.clone(), s.work(l.last_wco)));
        }
        if last_report.elapsed() > Duration::from_millis(150) {
            last_report = Instant::now();
            let _ = tx.send(FromPlotter::Progress { done, total, last_comment: last_comment.clone() });
            if !l.log.is_empty() {
                let _ = tx.send(FromPlotter::Log(std::mem::take(&mut l.log)));
            }
        }
    }
    let _ = tx.send(FromPlotter::Progress { done, total, last_comment: last_comment.clone() });
    l.wait_idle(Duration::from_secs(600), |s| {
        let _ = tx.send(FromPlotter::Status(s.clone(), None));
    })?;
    let _ = tx.send(FromPlotter::JobDone(label.to_string()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_fragmented_replies() {
        let mut p = ReplyParser::default();
        let mut r = p.feed(b"\x00\xffGrbl 1.1f ['$' for help]\r\nok\r\n<Idle|MPos:1.000,2");
        assert!(matches!(r[0], Reply::Banner(_)));
        assert!(matches!(r[1], Reply::Ok));
        assert_eq!(r.len(), 2);
        r = p.feed(b".000,0.000|FS:0,0>ok\n<Alarm|MPos:0,0,0|RXFault:4>\r\nerror:9\n");
        let Reply::Status(s) = &r[0] else { panic!() };
        assert_eq!(s.mpos, Some([1.0, 2.0, 0.0]));
        assert!(matches!(r[1], Reply::Ok));
        let Reply::Status(s2) = &r[2] else { panic!() };
        assert_eq!(s2.rx_fault, Some(4));
        assert!(check_status(s2).is_err());
        assert!(matches!(r[3], Reply::Error(9)));
    }
}
