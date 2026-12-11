//! A run of a tool: the process, what it prints, and how it ended.
//!
//! The tool writes to two pipes, read on a thread each; their lines come to
//! the window through a channel. A tool that shows progress by starting a
//! line again with `\r` (pct-recon) gets one line in the log that changes,
//! as on a terminal, rather than a line per update.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// What a pipe delivered.
#[derive(Debug, PartialEq)]
pub enum Piece {
    /// A finished line.
    Line(String),
    /// The line being written now, in place of the last one (empty: none).
    Live(String),
}

/// Turns the bytes of a pipe into [`Piece`]s: UTF-8 decoded whole even
/// when a character is split between two reads, `\n` ends a line, `\r`
/// starts the line again.
#[derive(Default)]
pub struct Lines {
    bytes: Vec<u8>,
    /// What has been written since the last `\r` or `\n`.
    line: String,
    /// What was on the line when it was started again with `\r`: still
    /// what a terminal shows until new text replaces it.
    shown: String,
    after_cr: bool,
}

impl Lines {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Piece> {
        self.bytes.extend_from_slice(data);
        let text = take_text(&mut self.bytes);
        let mut out = Vec::new();
        for c in text.chars() {
            match c {
                '\n' => {
                    // `text\r\n`: the line is the text before the `\r`.
                    let line = if self.line.is_empty() && self.after_cr {
                        std::mem::take(&mut self.shown)
                    } else {
                        std::mem::take(&mut self.line)
                    };
                    self.shown.clear();
                    self.after_cr = false;
                    out.push(Piece::Line(line));
                }
                '\r' => {
                    if !self.line.is_empty() {
                        self.shown = std::mem::take(&mut self.line);
                    }
                    self.after_cr = true;
                }
                c => {
                    self.after_cr = false;
                    self.line.push(c);
                }
            }
        }
        out.push(Piece::Live(self.live()));
        out
    }

    /// The end of the pipe: what is left is a line of its own.
    pub fn finish(&mut self) -> Vec<Piece> {
        let mut out = Vec::new();
        if !self.bytes.is_empty() {
            let rest = String::from_utf8_lossy(&std::mem::take(&mut self.bytes)).into_owned();
            self.line.push_str(&rest);
        }
        let live = self.live();
        if !live.is_empty() {
            out.push(Piece::Line(live));
        }
        out.push(Piece::Live(String::new()));
        self.line.clear();
        self.shown.clear();
        out
    }

    fn live(&self) -> String {
        if self.line.is_empty() {
            self.shown.clone()
        } else {
            self.line.clone()
        }
    }
}

/// The text at the front of `bytes`, up to a character that is not
/// complete yet; bytes that are no UTF-8 at all become `�`.
fn take_text(bytes: &mut Vec<u8>) -> String {
    let mut text = String::new();
    let mut start = 0;
    loop {
        match std::str::from_utf8(&bytes[start..]) {
            Ok(s) => {
                text.push_str(s);
                start = bytes.len();
                break;
            }
            Err(e) => {
                let valid = start + e.valid_up_to();
                text.push_str(std::str::from_utf8(&bytes[start..valid]).expect("valid up to"));
                match e.error_len() {
                    Some(n) => {
                        text.push('\u{FFFD}');
                        start = valid + n;
                    }
                    None => {
                        start = valid;
                        break;
                    }
                }
            }
        }
    }
    bytes.drain(..start);
    text
}

/// What a reader thread sends.
enum Msg {
    Piece { err: bool, piece: Piece },
    Closed,
}

/// A tool that is running.
pub struct Job {
    child: Child,
    rx: Receiver<Msg>,
    open_pipes: u8,
    started: Instant,
    stopped: bool,
}

/// How a run ended.
#[derive(Debug, Clone, Copy)]
pub enum Outcome {
    Finished(Duration),
    Failed(ExitStatus, Duration),
    Stopped(Duration),
}

impl Job {
    /// Start `exe` with `args`. `wake` is called when there is output, so
    /// that the window draws it without polling.
    pub fn start(
        exe: &Path,
        args: &[OsString],
        wake: impl Fn() + Clone + Send + 'static,
    ) -> Result<Job, String> {
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A console program started from a window would open a console
        // window of its own.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("{} could not be started: {e}", exe.display()))?;
        let (tx, rx) = channel();
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        spawn_reader(stdout, false, tx.clone(), wake.clone());
        spawn_reader(stderr, true, tx, wake);
        Ok(Job {
            child,
            rx,
            open_pipes: 2,
            started: Instant::now(),
            stopped: false,
        })
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Hand what has arrived to `log`; the outcome once the tool has ended
    /// and both pipes are read to the end.
    pub fn poll(&mut self, log: &mut Log) -> Option<Outcome> {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Piece { err, piece } => log.piece(err, piece),
                Msg::Closed => self.open_pipes -= 1,
            }
        }
        if self.open_pipes > 0 {
            return None;
        }
        let status = self.child.try_wait().ok()??;
        let t = self.elapsed();
        Some(if self.stopped {
            Outcome::Stopped(t)
        } else if status.success() {
            Outcome::Finished(t)
        } else {
            Outcome::Failed(status, t)
        })
    }

    pub fn stop(&mut self) {
        self.stopped = true;
        // Already ended: nothing to stop.
        let _ = self.child.kill();
    }
}

fn spawn_reader(
    mut pipe: impl Read + Send + 'static,
    err: bool,
    tx: Sender<Msg>,
    wake: impl Fn() + Send + 'static,
) {
    std::thread::spawn(move || {
        let mut lines = Lines::default();
        let mut buf = [0u8; 8192];
        let send = |pieces: Vec<Piece>| {
            for piece in pieces {
                let _ = tx.send(Msg::Piece { err, piece });
            }
        };
        loop {
            match pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    send(lines.feed(&buf[..n]));
                    wake();
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        send(lines.finish());
        let _ = tx.send(Msg::Closed);
        wake();
    });
}

/// What a log line is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// The tool's standard output.
    Out,
    /// The tool's standard error: its warnings and errors.
    Err,
    /// The window's own: the command line, notes.
    Note,
    Good,
    Bad,
}

/// What a tab shows of its last run.
#[derive(Default)]
pub struct Log {
    pub lines: Vec<(Kind, String)>,
    /// The line each pipe is writing (stdout, stderr).
    pub live: [Option<String>; 2],
}

/// A tool that prints without end must not eat the memory: the oldest
/// lines go first.
const MAX_LINES: usize = 100_000;

impl Log {
    pub fn clear(&mut self) {
        self.lines.clear();
        self.live = [None, None];
    }

    pub fn push(&mut self, kind: Kind, text: impl Into<String>) {
        if self.lines.len() >= MAX_LINES {
            self.lines.drain(..MAX_LINES / 10);
        }
        self.lines.push((kind, text.into()));
    }

    fn piece(&mut self, err: bool, piece: Piece) {
        let i = usize::from(err);
        match piece {
            Piece::Line(text) => {
                self.live[i] = None;
                self.push(if err { Kind::Err } else { Kind::Out }, text);
            }
            Piece::Live(text) => self.live[i] = (!text.is_empty()).then_some(text),
        }
    }

    /// Every line, the live ones last, as one text.
    pub fn text(&self) -> String {
        let mut out: Vec<&str> = self.lines.iter().map(|(_, l)| l.as_str()).collect();
        out.extend(self.live.iter().flatten().map(String::as_str));
        out.join("\n")
    }
}

/// `0:07`, `12:30`, `1:02:03`.
pub fn clock(t: Duration) -> String {
    let s = t.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(pieces: Vec<Piece>) -> Vec<String> {
        pieces
            .into_iter()
            .filter_map(|p| match p {
                Piece::Line(l) => Some(l),
                Piece::Live(_) => None,
            })
            .collect()
    }

    fn live(pieces: &[Piece]) -> &str {
        match pieces.last() {
            Some(Piece::Live(l)) => l,
            _ => panic!("a feed ends with the live line"),
        }
    }

    #[test]
    fn lines_are_cut_at_newlines_and_the_rest_waits_on_the_live_line() {
        let mut l = Lines::default();
        let p = l.feed(b"one\ntwo\nthr");
        assert_eq!(live(&p), "thr");
        assert_eq!(lines(p), ["one", "two"]);
        let p = l.feed(b"ee\n");
        assert_eq!(live(&p), "");
        assert_eq!(lines(p), ["three"]);
    }

    #[test]
    fn progress_written_with_a_carriage_return_replaces_the_live_line() {
        let mut l = Lines::default();
        let p = l.feed(b"\r   tracks (1 s)   ");
        assert_eq!(live(&p), "   tracks (1 s)   ");
        assert!(lines(p).is_empty());
        let p = l.feed(b"\r   tracks (2 s)   ");
        assert_eq!(live(&p), "   tracks (2 s)   ");
        let p = l.feed(b"\r");
        assert_eq!(live(&p), "   tracks (2 s)   ", "shown until replaced");
        let p = l.feed(b"   tracks: 2.5 s\n");
        assert_eq!(lines(p), ["   tracks: 2.5 s"]);
    }

    #[test]
    fn a_windows_line_end_is_one_line_end() {
        let mut l = Lines::default();
        assert_eq!(lines(l.feed(b"a\r\nb\r")), ["a"]);
        assert_eq!(lines(l.feed(b"\n")), ["b"]);
    }

    #[test]
    fn a_character_split_between_two_reads_is_decoded_whole() {
        let mut l = Lines::default();
        let bytes = "µm\n".as_bytes();
        let p = l.feed(&bytes[..1]);
        assert_eq!(live(&p), "");
        assert_eq!(lines(l.feed(&bytes[1..])), ["µm"]);
        // A byte that is no UTF-8 at all does not stop the rest.
        assert_eq!(lines(l.feed(b"a\xffb\n")), ["a\u{FFFD}b"]);
    }

    #[test]
    fn what_is_left_at_the_end_of_the_pipe_is_a_line() {
        let mut l = Lines::default();
        l.feed(b"done");
        let p = l.finish();
        assert_eq!(p, [Piece::Line("done".into()), Piece::Live(String::new())]);
    }

    #[test]
    fn a_log_keeps_the_newest_lines() {
        let mut log = Log::default();
        for i in 0..MAX_LINES + 1 {
            log.push(Kind::Out, i.to_string());
        }
        assert!(log.lines.len() <= MAX_LINES);
        assert_eq!(log.lines.last().unwrap().1, MAX_LINES.to_string());
    }

    #[test]
    fn a_run_time_reads_as_a_clock() {
        assert_eq!(clock(Duration::from_secs(7)), "0:07");
        assert_eq!(clock(Duration::from_secs(750)), "12:30");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
    }

    /// Run this test program itself as the tool, which every platform
    /// has: `--list` prints its tests and ends well, an unknown option
    /// ends with an error on standard error.
    fn run_self(arg: &str) -> (Outcome, Log) {
        let exe = std::env::current_exe().unwrap();
        let mut job = Job::start(&exe, &[arg.into()], || {}).unwrap();
        let mut log = Log::default();
        let start = Instant::now();
        loop {
            if let Some(outcome) = job.poll(&mut log) {
                return (outcome, log);
            }
            assert!(start.elapsed() < Duration::from_secs(60), "no end");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_run_brings_what_the_tool_prints_and_how_it_ended() {
        let (outcome, log) = run_self("--list");
        assert!(matches!(outcome, Outcome::Finished(_)), "{outcome:?}");
        assert!(
            log.lines
                .iter()
                .any(|(k, l)| *k == Kind::Out && l.contains("a_run_brings_what_the_tool_prints")),
            "{:?}",
            log.lines
        );
        assert_eq!(log.live, [None, None]);
    }

    #[test]
    fn a_tool_that_fails_is_a_failed_run_with_its_error_in_the_log() {
        let (outcome, log) = run_self("--no-such-option-of-the-harness");
        let Outcome::Failed(status, _) = outcome else {
            panic!("{outcome:?}");
        };
        assert!(!status.success());
        assert!(log.lines.iter().any(|(k, _)| *k == Kind::Err));
    }
}
