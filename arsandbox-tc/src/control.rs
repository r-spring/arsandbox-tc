// AR Sandbox TC: the control port (part 6, program shell): today's control-pipe commands as text lines over TCP on
// 127.0.0.1, one answer line per command. This is the protocol and its transport; the main loop does the actions.
// Copyright (C) 2026 the AR Sandbox TC authors. Command words and argument rules from the control-pipe block of
// Sandbox.cpp (the AR Sandbox by Oliver Kreylos and its fork, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::settings;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Longest command line accepted, in bytes, without its line end (the C++ pipe's limit).
pub const MAX_LINE: usize = 16 * 1024;
/// Connections served at once; one more is told so and closed.
const MAX_CLIENTS: usize = 4;
/// How long a connection may stay silent: there are only `MAX_CLIENTS` places.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a connection waits for a response write to complete before giving up its slot.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a connection waits for the main loop, which answers within a frame while it runs.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// One command. A word that sets a setting of this version (`waterSpeed 2`, `colorMap x.cpt`) is a `Set`, exactly as
/// `set` is, so the settings table's checks apply to both. File names are the rest of the line, spaces included.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// A setting's name and its checked value, in the form `settings::Settings::set` takes.
    Set { name: &'static str, value: String },
    Get(&'static str),
    /// Adds to the rate of rain everywhere, in cm/s; Sandbox.cpp holds the total within -3 to 3.
    AddWater(f64),
    /// The same at half the rate.
    AddWaterGentle(f64),
    WaterClear,
    /// Answered `pong`, or `pong <word>` when one word follows.
    Ping(Option<String>),
    Screenshot(String),
    DumpFiltered(String),
    DumpWater(String),
    /// A world by name (a world file's name without `.toml`).
    World(String),
    /// The next (1) or previous (-1) world.
    StepWorld(isize),
    Quit,
}

impl Command {
    /// The file a screenshot or dump command writes.
    pub fn file_mut(&mut self) -> Option<&mut String> {
        match self {
            Command::Screenshot(f) | Command::DumpFiltered(f) | Command::DumpWater(f) => Some(f),
            _ => None,
        }
    }
}

/// A command and where its one answer line goes: `ok`, a value, or `error ...`.
pub type Request = (Command, Sender<String>);

/// The C++ words that set a setting of this version, and the setting each sets.
const SETTING_WORDS: &[(&str, &str)] = &[
    ("waterSpeed", "waterSpeed"),
    ("waterMaxSteps", "waterMaxSteps"),
    ("waterAttenuation", "waterAttenuation"),
    ("rainStrength", "rainStrength"),
    ("evaporationRate", "evaporationRate"),
    ("snowLine", "snowLine"),
    ("snowMelt", "snowMelt"),
    ("colorMap", "heightColorMap"),
    ("heightMapPlane", "heightMapPlane"),
    ("useContourLines", "useContourLines"),
    ("contourLineSpacing", "contourLineSpacing"),
    ("waterColor", "waterColor"),
    ("waterReflectionColor", "waterReflectionColor"),
    ("waterLook", "waterLook"),
    ("waterSolver", "waterSolver"),
];

/// Every other word of the C++ control pipe: features that come in later versions.
const NOT_IN_THIS_VERSION: &[&str] = &[
    "waterMode", "waterRoughness", "waterAbsorption", "colorCycle", "waveBurst",
    "heartsBurst", "worldLabel", "worldReset", "dippingBed", "foldedDippingBed", "dippingBedThickness", "toy", "toyLoad",
    "toyReload", "toyOpacity", "toyElev", "toyBlend", "toyMouse", "toyChannel", "toyMask", "toyEvery", "crust",
    "crustReset", "crustBand", "crustBloomTime", "crustDisturb", "crustSlimeSuppress", "rd", "rdSeed", "rdClear",
    "rdRegime", "rdRestart", "rdColor", "rdInvert", "rdRange", "rdSpeed", "rdTrailFeed", "rdGraze", "rdSnapshotEvery",
    "physarum", "physarumClear", "physarumSeed", "physarumSense", "physarumPreset", "physarumColor", "slimeColor",
    "physarumCrustSuppress", "crustSuppress", "abyss", "abyssSprites", "abyssReset", "whaleControl", "abyssSeaLevel",
    "spawnWhale", "spawnKraken", "sculptAt", "sculptReset", "eggs", "eggStatus", "eggFire",
];

/// Parses one line; words are matched ignoring case, as the C++ `isToken` does. `Err` is the whole answer line.
pub fn parse(line: &str) -> Result<Command, String> {
    fn err<T>(sentence: String) -> Result<T, String> {
        Err(format!("error {sentence}"))
    }
    let line = line.trim();
    let (word, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(w, r)| (w, r.trim()));
    let is = |w: &str| word.eq_ignore_ascii_case(w);
    let mut args = rest.split_whitespace();
    let first_arg = args.next();
    let second_arg = args.next();
    let file = || if rest.is_empty() { err(format!("{word} takes a file name")) } else { Ok(rest.to_string()) };
    if let Some((_, name)) = SETTING_WORDS.iter().find(|(w, _)| is(w)) {
        return settings::check(name, rest).map(|name| Command::Set { name, value: rest.to_string() }).or_else(err);
    }
    if is("addWater") || is("addWaterGentle") {
        // As in C++, words after the rate are ignored.
        let Some(rate) = first_arg.and_then(|a| a.parse::<f64>().ok()).filter(|r| r.is_finite()) else {
            return err(format!("{word} takes a rate in cm per second"));
        };
        Ok(if is("addWater") { Command::AddWater(rate) } else { Command::AddWaterGentle(rate) })
    } else if is("waterClear") {
        Ok(Command::WaterClear)
    } else if is("ping") {
        Ok(Command::Ping(first_arg.filter(|_| second_arg.is_none()).map(str::to_string)))
    } else if is("get") {
        match (first_arg, second_arg) {
            (Some(name), None) => settings::find(name).map(|d| Command::Get(d.name)).ok_or(format!("error unknown setting {name}")),
            _ => err("get takes one setting name".into()),
        }
    } else if is("set") {
        let Some((name, value)) = rest.split_once(char::is_whitespace) else {
            return err("set takes a setting name and a value".into());
        };
        settings::check(name, value).map(|name| Command::Set { name, value: value.trim().to_string() }).or_else(err)
    } else if is("screenshot") {
        file().map(Command::Screenshot)
    } else if is("dumpFiltered") {
        file().map(Command::DumpFiltered)
    } else if is("dumpWater") {
        file().map(Command::DumpWater)
    } else if is("world") {
        if rest.is_empty() { err("world takes a world's name".into()) } else { Ok(Command::World(rest.to_string())) }
    } else if is("nextWorld") || is("previousWorld") {
        Ok(Command::StepWorld(if is("nextWorld") { 1 } else { -1 }))
    } else if is("quit") {
        Ok(Command::Quit)
    } else if NOT_IN_THIS_VERSION.iter().any(|w| is(w)) {
        Err("error not in this version".into())
    } else {
        Err("error unknown command".into())
    }
}

/// Releases a client slot even if the connection thread unwinds.
struct ClientGuard(Arc<AtomicUsize>);

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The control port: a listener on 127.0.0.1 with a thread per connection; the main loop takes the requests.
pub struct ControlPort {
    requests: Receiver<Request>,
    port: u16,
    stop: Arc<AtomicBool>,
    listener: Option<JoinHandle<()>>,
}

impl ControlPort {
    /// Listens on 127.0.0.1:`port` (0: any free port). Holding the port is also the single-instance lock.
    pub fn start(port: u16) -> Result<ControlPort, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| match e.kind() {
            io::ErrorKind::AddrInUse => format!(
                "The sandbox is already running: its control port 127.0.0.1:{port} is in use. If no sandbox is \
                 running, another program has this port; choose another controlPort in sandbox.toml."
            ),
            _ => format!("The control port 127.0.0.1:{port} cannot be opened ({e}); choose another controlPort in sandbox.toml."),
        })?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (tx, requests) = mpsc::channel();
        let clients = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = stream else {
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if clients.load(Ordering::Acquire) >= MAX_CLIENTS {
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let _ = writeln!(stream, "error too many connections");
                    continue;
                }
                clients.fetch_add(1, Ordering::AcqRel);
                let guard = ClientGuard(clients.clone());
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let _guard = guard;
                    let _ = serve(stream, &tx);
                });
            }
        });
        Ok(ControlPort { requests, port, stop, listener: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The requests that arrived since the last call, without waiting. Each wants one answer line.
    pub fn pending(&self) -> mpsc::TryIter<'_, Request> {
        self.requests.try_iter()
    }
}

impl Drop for ControlPort {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wake the blocking accept() cleanly without busy-polling.
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(50));
        if let Some(t) = self.listener.take() {
            let _ = t.join();
        }
    }
}

/// Answers one connection's lines in order; a line that parses goes to the main loop and waits for its answer.
fn serve(stream: TcpStream, requests: &Sender<Request>) -> io::Result<()> {
    // A client that keeps a connection open and says nothing gives its place back after this long.
    stream.set_read_timeout(Some(IDLE_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let _ = stream.set_nodelay(true);
    let mut out = stream.try_clone()?;
    let mut input = BufReader::new(stream);
    let mut buf = Vec::new();
    let mut first = true;
    while let Some(fits) = read_line(&mut input, &mut buf)? {
        let line = String::from_utf8_lossy(&buf);
        // A web page can reach this port but cannot choose its first line. A cut first line cannot be checked for
        // HTTP/, so it is closed the same way.
        if std::mem::take(&mut first) && (!fits || looks_like_http(&line)) {
            return Ok(());
        }
        let answer = if !fits {
            format!("error the line is longer than {MAX_LINE} bytes")
        } else if line.trim().is_empty() {
            continue;
        } else {
            match parse(&line) {
                Ok(command) => ask(requests, command),
                Err(answer) => answer,
            }
        };
        if answer.contains(['\r', '\n']) {
            writeln!(out, "{}", answer.replace(['\r', '\n'], " "))?;
        } else {
            writeln!(out, "{answer}")?;
        }
    }
    Ok(())
}

fn ask(requests: &Sender<Request>, command: Command) -> String {
    let (tx, rx) = mpsc::channel();
    if requests.send((command, tx)).is_err() {
        return "error the sandbox is closing".into();
    }
    rx.recv_timeout(ANSWER_TIMEOUT).unwrap_or_else(|_| "error the sandbox did not answer".into())
}

/// `GET / HTTP/1.1` and the like: a method word, a path and the HTTP version.
fn looks_like_http(line: &str) -> bool {
    let mut it = line.split_whitespace();
    matches!((it.next(), it.next(), it.next(), it.next()), (Some(_), Some(_), Some(version), None) if version.starts_with("HTTP/"))
}

/// Reads one line into `buf` without its line end: `None` at the end of the stream, `Some(false)` for a line longer
/// than MAX_LINE, whose rest is skipped.
fn read_line(r: &mut impl BufRead, buf: &mut Vec<u8>) -> io::Result<Option<bool>> {
    buf.clear();
    // Room for the line and a CR LF.
    if r.by_ref().take(MAX_LINE as u64 + 2).read_until(b'\n', buf)? == 0 {
        return Ok(None);
    }
    let ended = buf.last() == Some(&b'\n');
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    if buf.len() <= MAX_LINE {
        return Ok(Some(true));
    }
    if !ended {
        loop {
            let chunk = r.fill_buf()?;
            if chunk.is_empty() {
                break;
            }
            match chunk.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    r.consume(i + 1);
                    break;
                }
                None => {
                    let len = chunk.len();
                    r.consume(len);
                }
            }
        }
    }
    Ok(Some(false))
}

/// Sends one command to the sandbox on this PC and returns its answer (`arsandbox-tc --send`). An `error ...` answer
/// is an `Err` too, so a script sees it in the exit code.
pub fn send(port: u16, line: &str) -> Result<String, String> {
    let line = line.trim();
    if line.is_empty() || line.contains(['\n', '\r']) {
        return Err("Give one command, on one line.".into());
    }
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    // Windows retries a refused loopback connect for about 2 s before saying so; a shorter limit reads as a timeout.
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).map_err(|e| match e.kind() {
        io::ErrorKind::ConnectionRefused => format!("The sandbox is not running (nothing listens on 127.0.0.1:{port})."),
        _ => format!("The sandbox cannot be reached on 127.0.0.1:{port}: {e}"),
    })?;
    let _ = stream.set_nodelay(true);
    let mut answer = String::new();
    stream
        .set_read_timeout(Some(ANSWER_TIMEOUT + Duration::from_secs(5)))
        .and_then(|_| stream.set_write_timeout(Some(Duration::from_secs(5))))
        .and_then(|_| (&stream).write_all(line.as_bytes()))
        .and_then(|_| (&stream).write_all(b"\n"))
        .and_then(|_| BufReader::new(&stream).read_line(&mut answer))
        .map_err(|e| format!("The sandbox did not answer: {e}"))?;
    match answer.trim_end() {
        "" => Err("The sandbox closed the connection without an answer.".into()),
        a if a.starts_with("error") => Err(a.to_string()),
        a => Ok(a.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in main loop: answers `pong` to ping, the value to get, `ok` to the rest, and hands each command to the
    /// test, until `quit`.
    fn start() -> (u16, Receiver<Command>) {
        let control = ControlPort::start(0).unwrap();
        let port = control.port();
        let (seen_tx, seen) = mpsc::channel();
        std::thread::spawn(move || loop {
            for (command, reply) in control.pending() {
                let answer = match &command {
                    Command::Ping(None) => "pong".to_string(),
                    Command::Ping(Some(word)) => format!("pong {word}"),
                    Command::Get(name) => settings::Settings::default().get(name).unwrap(),
                    _ => "ok".into(),
                };
                let quit = command == Command::Quit;
                reply.send(answer).unwrap();
                seen_tx.send(command).unwrap();
                if quit {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        });
        (port, seen)
    }

    // Scope 06, check 4: every command of the list once, through a real TCP connection.
    #[test]
    fn every_command_once() {
        let (port, seen) = start();
        let set = |name, value: &str| Command::Set { name, value: value.into() };
        let file = |f: &str| f.to_string();
        for (line, answer, command) in [
            ("waterSpeed 2", "ok", set("waterSpeed", "2")),
            ("waterMaxSteps 40", "ok", set("waterMaxSteps", "40")),
            ("waterAttenuation 0.01", "ok", set("waterAttenuation", "0.01")),
            ("rainStrength 0.5", "ok", set("rainStrength", "0.5")),
            ("evaporationRate -0.01", "ok", set("evaporationRate", "-0.01")),
            ("snowLine 15", "ok", set("snowLine", "15")),
            ("snowMelt 0.1", "ok", set("snowMelt", "0.1")),
            ("addWater 0.5", "ok", Command::AddWater(0.5)),
            ("addWaterGentle -1 extra", "ok", Command::AddWaterGentle(-1.0)),
            ("WATERCLEAR", "ok", Command::WaterClear),
            ("colorMap VanillaTopo.cpt", "ok", set("heightColorMap", "VanillaTopo.cpt")),
            ("heightMapPlane 0 0 1 -120", "ok", set("heightMapPlane", "0 0 1 -120")),
            ("useContourLines off", "ok", set("useContourLines", "off")),
            ("contourLineSpacing 1.5", "ok", set("contourLineSpacing", "1.5")),
            ("ping", "pong", Command::Ping(None)),
            ("ping 42", "pong 42", Command::Ping(Some("42".into()))),
            ("get waterspeed", "1.0", Command::Get("waterSpeed")),
            ("set waterEdgeWalls false", "ok", set("waterEdgeWalls", "false")),
            ("screenshot shot 1.png", "ok", Command::Screenshot(file("shot 1.png"))),
            ("dumpFiltered f.dump", "ok", Command::DumpFiltered(file("f.dump"))),
            ("dumpWater w.dump", "ok", Command::DumpWater(file("w.dump"))),
            ("waterColor 0.2 0.4 0.9", "ok", set("waterColor", "0.2 0.4 0.9")),
            ("waterReflectionColor 1 1 0", "ok", set("waterReflectionColor", "1 1 0")),
            ("world Coral Lagoon", "ok", Command::World("Coral Lagoon".into())),
            ("nextWorld", "ok", Command::StepWorld(1)),
            ("previousWorld", "ok", Command::StepWorld(-1)),
            ("quit", "ok", Command::Quit),
        ] {
            assert_eq!(send(port, line), Ok(answer.to_string()), "{line}");
            assert_eq!(seen.recv().unwrap(), command, "{line}");
        }
    }

    #[test]
    fn wrong_lines_are_answered_without_reaching_the_main_loop() {
        let control = ControlPort::start(0).unwrap();
        for (line, answer) in [
            ("waterRoughness 0.2", "error not in this version"),
            ("waterColor 0.2 0.4 2", "error waterColor must be between 0 and 1"),
            ("world", "error world takes a world's name"),
            ("RDSEED", "error not in this version"),
            ("frobnicate", "error unknown command"),
            ("waterSpeed", "error waterSpeed takes a number"),
            ("waterSpeed 1 2", "error waterSpeed takes a number"),
            ("waterSpeed 50", "error waterSpeed must be between 0 and 10"),
            ("useContourLines maybe", "error useContourLines takes on or off"),
            ("heightMapPlane 0 0 1", "error heightMapPlane takes four numbers"),
            ("contourLineSpacing 0", "error contourLineSpacing must be between 0.1 and 100"),
            ("colorMap", "error heightColorMap takes a name"),
            ("addWater lots", "error addWater takes a rate in cm per second"),
            ("get nothing", "error unknown setting nothing"),
            ("set waterSpeed", "error set takes a setting name and a value"),
            ("screenshot", "error screenshot takes a file name"),
        ] {
            assert_eq!(send(control.port(), line), Err(answer.to_string()), "{line}");
        }
        assert!(control.pending().next().is_none());
    }

    #[test]
    fn web_request_is_closed_without_an_answer() {
        let control = ControlPort::start(0).unwrap();
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, control.port())).unwrap();
        s.write_all(b"POST /x HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\n\r\nwaterClear\n").unwrap();
        let mut got = Vec::new();
        let _ = s.read_to_end(&mut got); // a reset counts as closed too
        assert!(got.is_empty());
        assert!(control.pending().next().is_none());
    }

    #[test]
    fn overlong_line_is_dropped_with_an_error() {
        let control = ControlPort::start(0).unwrap();
        let s = TcpStream::connect((Ipv4Addr::LOCALHOST, control.port())).unwrap();
        let mut text = b"frobnicate\n".to_vec();
        text.extend(vec![b'a'; MAX_LINE + 1]);
        text.push(b'\n');
        text.extend(vec![b'a'; MAX_LINE]);
        text.extend(b"\r\nfrobnicate\n");
        (&s).write_all(&text).unwrap();
        let answers: Vec<String> = BufReader::new(&s).lines().take(4).map(Result::unwrap).collect();
        assert_eq!(
            answers,
            ["error unknown command", "error the line is longer than 16384 bytes", "error unknown command", "error unknown command"]
        );
    }

    #[test]
    fn second_start_says_already_running_and_send_needs_a_sandbox() {
        let first = ControlPort::start(0).unwrap();
        let e = ControlPort::start(first.port()).err().unwrap();
        assert!(e.starts_with("The sandbox is already running"), "{e}");
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        let e = send(free, "ping").unwrap_err();
        assert!(e.starts_with("The sandbox is not running"), "{e}");
        assert_eq!(send(first.port(), "ping\nquit"), Err("Give one command, on one line.".into()));
        // Dropping ControlPort stops the listener thread and frees the port immediately.
        let port = first.port();
        drop(first);
        let rebound = ControlPort::start(port).expect("port freed on drop");
        assert_eq!(rebound.port(), port);
    }
}
