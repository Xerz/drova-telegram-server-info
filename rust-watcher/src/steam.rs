use crate::store::valid_build;
use anyhow::{Context, Result, bail, ensure};
use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, poll};
use nix::pty::openpty;
use nix::sys::signal::{Signal, killpg};
use nix::sys::termios::{SetArg, cfmakeraw, tcgetattr, tcsetattr};
use nix::unistd::Pid;
use regex::Regex;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const PROMPT: &[u8] = b"Steam>";
const OUTPUT_LIMIT: usize = 8_000_000;
static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
// SteamCMD prints some Windows directories with a literal trailing separator.
// Match only a complete path field on its own line. Leave escaped quotes,
// already escaped separators and every build/branch field to the VDF parser.
static WINDOWS_DIRECTORY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?mi)^([ \t]*"(?:workingdir|path|executable|installed path|install location)"[ \t]+"#,
        r#""(?:[^"\r\n]*[^"\\\r\n])?\\)("[ \t]*\r?)$"#,
    ))
    .unwrap()
});
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^\s*("(?:\\.|[^"\\])*"|[{}])"#).unwrap());
static REFRESH_ERROR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("(?i)failed|not logged|not online").unwrap());

enum Vdf<'a> {
    Object(BTreeMap<&'a str, Vdf<'a>>),
    String(&'a str),
}

impl<'a> Vdf<'a> {
    fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Object(value) => value.get(key),
            _ => None,
        }
    }

    fn parse(tokens: &mut impl Iterator<Item = &'a str>, depth: u8) -> Option<Self> {
        if depth > 64 {
            return None;
        }
        let mut object = BTreeMap::new();
        loop {
            let key = tokens.next()?;
            if key == "}" {
                return Some(Self::Object(object));
            }
            let key = key.strip_prefix('"')?.strip_suffix('"')?;
            let value = match tokens.next()? {
                "{" => Self::parse(tokens, depth + 1)?,
                value => Self::String(value.strip_prefix('"')?.strip_suffix('"')?),
            };
            if object.insert(key, value).is_some() {
                return None;
            }
        }
    }
}

fn app_info(output: &str, appid: u32) -> Option<String> {
    let output = ANSI.replace_all(output, "");
    let output = WINDOWS_DIRECTORY.replace_all(&output, r"$1\$2");
    let start = Regex::new(&format!(r#""{appid}"\s*\{{"#))
        .ok()?
        .find(&output)?
        .end()
        - 1;
    let input = &output[start..];
    let mut quoted = false;
    let mut escaped = false;
    let mut depth = 0;
    let mut end = None;
    for (i, ch) in input.char_indices() {
        if quoted {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
        } else {
            match ch {
                '"' => quoted = true,
                '{' => {
                    depth += 1;
                    if depth > 64 {
                        return None;
                    }
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    let mut object = &input[..end?];
    let mut tokens = Vec::new();
    while !object.is_empty() {
        let captures = TOKEN.captures(object)?;
        tokens.push(captures.get(1)?.as_str());
        object = &object[captures.get(0)?.end()..];
    }
    let mut tokens = tokens.into_iter();
    if tokens.next()? != "{" {
        return None;
    }
    match Vdf::parse(&mut tokens, 1)?
        .get("depots")?
        .get("branches")?
        .get("public")?
        .get("buildid")?
    {
        Vdf::String(build) if valid_build(build) => Some(build.to_string()),
        _ => None,
    }
}

struct Session {
    child: Child,
    master: File,
    buffer: Vec<u8>,
}

impl Session {
    fn spawn(path: &PathBuf) -> Result<Self> {
        let pty = openpty(None, None)?;
        fcntl(&pty.master, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        fcntl(&pty.slave, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        let mut mode = tcgetattr(&pty.slave)?;
        cfmakeraw(&mut mode);
        tcsetattr(&pty.slave, SetArg::TCSANOW, &mode)?;
        let flags = OFlag::from_bits_truncate(fcntl(&pty.master, FcntlArg::F_GETFL)?);
        fcntl(&pty.master, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))?;
        let slave = File::from(pty.slave);
        let child = Command::new(path)
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .process_group(0)
            .env_remove("STEAM_WATCHER_TOKEN")
            .env_remove("EPIC_CLIENT_ID")
            .env_remove("EPIC_CLIENT_SECRET")
            .env_remove("RUST_RELEASE_STATE_FILE")
            .spawn()?;
        Ok(Self {
            child,
            master: File::from(pty.master),
            buffer: Vec::new(),
        })
    }

    fn await_fd(&self, expected: PollFlags, deadline: Instant, stop: &AtomicBool) -> Result<()> {
        loop {
            ensure!(!stop.load(Ordering::Relaxed), "steamcmd shutdown");
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("steamcmd timeout")?;
            let mut fds = [PollFd::new(self.master.as_fd(), expected)];
            let millis = remaining.as_millis().clamp(1, 200) as u16;
            match poll(&mut fds, millis) {
                Ok(0) | Err(nix::errno::Errno::EINTR) => continue,
                Ok(_) => {
                    let actual = fds[0].revents().unwrap_or(PollFlags::empty());
                    ensure!(actual.contains(expected), "steamcmd disconnected");
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn read_prompt(&mut self, deadline: Instant, stop: &AtomicBool) -> Result<String> {
        // Only re-scan at most PROMPT.len() bytes of already-seen output on each read.
        let mut scan = 0;
        let mut data = [0; 65536];
        loop {
            if let Some(position) = self.buffer[scan..]
                .windows(PROMPT.len())
                .position(|v| v == PROMPT)
            {
                let end = scan + position + PROMPT.len();
                let result = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
                self.buffer.drain(..end);
                return Ok(result);
            }
            scan = self.buffer.len().saturating_sub(PROMPT.len() - 1);
            self.await_fd(PollFlags::POLLIN, deadline, stop)?;
            match self.master.read(&mut data) {
                Ok(0) => bail!("steamcmd disconnected"),
                Ok(bytes) => {
                    ensure!(
                        self.buffer.len() + bytes <= OUTPUT_LIMIT,
                        "steamcmd output limit"
                    );
                    self.buffer.extend_from_slice(&data[..bytes]);
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn command(&mut self, input: &str, timeout: Duration, stop: &AtomicBool) -> Result<String> {
        let deadline = Instant::now() + timeout;
        let command = format!("{input}\n");
        let mut data = command.as_bytes();
        while !data.is_empty() {
            self.await_fd(PollFlags::POLLOUT, deadline, stop)?;
            match self.master.write(data) {
                Ok(0) => bail!("steamcmd write failed"),
                Ok(bytes) => data = &data[bytes..],
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        }
        self.read_prompt(deadline, stop)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let group = Pid::from_raw(self.child.id() as i32);
        let _ = killpg(group, Signal::SIGTERM);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => {
                    // The launcher can die before SteamCMD or its helpers.
                    let _ = killpg(group, Signal::SIGKILL);
                    return;
                }
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                _ => break,
            }
        }
        let _ = killpg(group, Signal::SIGKILL);
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
pub enum BuildError {
    Metadata,
    Transport,
}

pub struct Steam {
    session: Option<Session>,
    path: PathBuf,
    timeout: Duration,
    startup: Duration,
}

impl Steam {
    pub fn new(path: PathBuf, timeout: Duration, startup: Duration) -> Self {
        Self {
            session: None,
            path,
            timeout,
            startup,
        }
    }

    fn start(&mut self, stop: &AtomicBool) -> Result<&mut Session> {
        if let Some(session) = self.session.as_mut()
            && session.child.try_wait()?.is_some()
        {
            self.session.take();
        }
        if self.session.is_none() {
            let mut session = Session::spawn(&self.path)?;
            session.read_prompt(Instant::now() + self.startup, stop)?;
            let login = session.command("login anonymous", self.startup, stop)?;
            ensure!(
                login.contains("OK") && !login.contains("Failure") && !login.contains("FAILED"),
                "steamcmd login failed"
            );
            self.session = Some(session);
        }
        Ok(self.session.as_mut().unwrap())
    }

    pub fn refresh(&mut self, stop: &AtomicBool) -> bool {
        let timeout = self.timeout;
        let refreshed = self
            .start(stop)
            .and_then(|s| s.command("app_info_update 1", timeout, stop))
            .is_ok_and(|s| !REFRESH_ERROR.is_match(&s));
        if !refreshed {
            self.session.take();
        }
        refreshed
    }

    pub fn build(
        &mut self,
        appid: u32,
        stop: &AtomicBool,
    ) -> std::result::Result<String, BuildError> {
        let timeout = self.timeout;
        let Some(session) = &mut self.session else {
            return Err(BuildError::Transport);
        };
        for attempt in 0..3 {
            let output = match session.command(&format!("app_info_print {appid}"), timeout, stop) {
                Ok(output) => output,
                Err(_) => {
                    self.session.take();
                    return Err(BuildError::Transport);
                }
            };
            if let Some(build) = app_info(&output, appid) {
                return Ok(build);
            }
            if attempt < 2 {
                wait(Duration::from_millis(500 * (attempt + 1)), stop);
            }
        }
        Err(BuildError::Metadata)
    }
}

pub fn wait(duration: Duration, stop: &AtomicBool) {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) {
        if let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            thread::sleep(remaining.min(Duration::from_millis(100)));
        } else {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_directory_separators_do_not_hide_public_builds() {
        let data = include_str!("../tests/fixtures/windows-paths.vdf");
        assert_eq!(app_info(data, 730).as_deref(), Some("98765"));
        let crlf = data.replace('\n', "\r\n");
        assert_eq!(app_info(&crlf, 730).as_deref(), Some("98765"));
        let escaped = data.replace("\\\"\n", "\\\\\"\n");
        assert_eq!(app_info(&escaped, 730).as_deref(), Some("98765"));
        for bad in [
            data.replace("workingdir", "unknown"),
            data.replace("98765", "98765\\"),
            data.replace("98765", "bad"),
            data.replace("    }\n}\nSteam>", "    }\nSteam>"),
            data.replace("98765", "98765\" \"buildid\" \"222"),
        ] {
            assert!(app_info(&bad, 730).is_none());
        }
    }

    #[test]
    fn parses_only_complete_public_metadata() {
        assert_eq!(
            app_info(
                include_str!("../../specs/v2/fixtures/steam/public.vdf"),
                730
            )
            .as_deref(),
            Some("12345")
        );
        assert!(
            app_info(
                include_str!("../../specs/v2/fixtures/steam/missing.vdf"),
                730
            )
            .is_none()
        );
        assert!(
            app_info(
                include_str!("../../specs/v2/fixtures/steam/truncated.vdf"),
                730
            )
            .is_none()
        );
        assert!(app_info(include_str!("../../specs/v2/fixtures/steam/cold.txt"), 730).is_none());
    }
}
