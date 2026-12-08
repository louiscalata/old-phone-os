// SPDX-License-Identifier: GPL-3.0-or-later
use opos_nm::{CommandRunner, RunnerError};
use std::{
    process::{Command, Stdio},
    time::Duration,
};

pub(crate) struct ReadRunner<'a> {
    host_reads: bool,
    program: &'a str,
    deadline: Duration,
    stdout_limit: usize,
}

impl ReadRunner<'_> {
    pub(crate) fn new(host_reads: bool) -> Self {
        Self {
            host_reads,
            program: "nmcli",
            deadline: Duration::from_secs(10),
            stdout_limit: 64 * 1024,
        }
    }
}

impl CommandRunner for ReadRunner<'_> {
    fn run(&mut self, args: &[&str]) -> Result<String, RunnerError> {
        if !self.host_reads {
            return Err(RunnerError::MissingOrFailed);
        }
        let mut command = Command::new(self.program);
        command
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        let output = run_bounded(&mut command, self.deadline, self.stdout_limit)
            .map_err(|_| RunnerError::MissingOrFailed)?;
        String::from_utf8(output).map_err(|_| RunnerError::MissingOrFailed)
    }
}

fn run_bounded(
    command: &mut Command,
    deadline: Duration,
    stdout_limit: usize,
) -> std::io::Result<Vec<u8>> {
    use std::{
        io::{self, Read},
        sync::mpsc,
        thread,
        time::Instant,
    };

    let start = Instant::now();
    let time_left = || {
        deadline
            .checked_sub(start.elapsed())
            .ok_or(io::ErrorKind::TimedOut)
    };
    let mut child = command.spawn()?;
    let result = (|| {
        let stdout = child.stdout.take().expect("stdout was piped");
        let (send, receive) = mpsc::channel();
        // Drop the join handle so an inherited pipe cannot keep this call waiting.
        thread::Builder::new().spawn(move || {
            let mut output = Vec::new();
            // Read one extra byte to distinguish an exact fit from overflow.
            let result = stdout
                .take(stdout_limit.saturating_add(1) as u64)
                .read_to_end(&mut output)
                .map(|_| output);
            let _ = send.send(result);
        })?;
        let output = receive
            .recv_timeout(time_left()?)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut.into(),
                mpsc::RecvTimeoutError::Disconnected => io::Error::other(error),
            })??;
        if output.len() > stdout_limit {
            return Err(io::Error::other("command stdout limit exceeded"));
        }

        loop {
            time_left()?;
            if let Some(status) = child.try_wait()? {
                time_left()?;
                return if status.success() {
                    Ok(output)
                } else {
                    Err(io::Error::other("command failed"))
                };
            }
            thread::sleep(time_left()?.min(Duration::from_millis(5)));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

/// What a finished command left behind. `code` is `None` after a signal.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Captured {
    pub(crate) code: Option<i32>,
    /// Empty under [`StdoutPolicy::Drop`].
    pub(crate) stdout: Vec<u8>,
    /// At most the stderr limit; anything beyond it was read and dropped.
    pub(crate) stderr: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureError {
    NotFound,
    CannotRun,
    TimedOut,
    StdoutTooLarge,
}

/// What to do with the child's stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StdoutPolicy {
    /// Keep up to this many bytes; more is [`CaptureError::StdoutTooLarge`]
    /// and the child is killed.
    Limit(usize),
    /// Read and discard everything, so output can neither block nor fail a
    /// command that must be left to finish.
    Drop,
}

/// How long the pipes may take to reach end of file once the child has exited.
/// It does not depend on how much of the deadline is left, so output written
/// just before the deadline is still collected; a call lasts at most the
/// deadline plus this.
const PIPE_GRACE: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    overflowed: bool,
}

type Shared = std::sync::Arc<std::sync::Mutex<Kept>>;

fn kept(shared: &Shared) -> std::sync::MutexGuard<'_, Kept> {
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Reads `pipe` to its end on a detached thread, keeping the first `limit`
/// bytes and dropping the rest so the writer never blocks. The receiver fires
/// at end of file.
fn drain(
    mut pipe: impl std::io::Read + Send + 'static,
    limit: usize,
) -> std::io::Result<(Shared, std::sync::mpsc::Receiver<()>)> {
    let shared = Shared::default();
    let sink = Shared::clone(&shared);
    let (send, receive) = std::sync::mpsc::channel();
    // The join handle is dropped so an inherited pipe cannot keep the caller waiting.
    std::thread::Builder::new().spawn(move || {
        let mut chunk = [0; 512];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => {
                    let mut kept = kept(&sink);
                    let room = limit.saturating_sub(kept.bytes.len());
                    kept.bytes.extend_from_slice(&chunk[..count.min(room)]);
                    kept.overflowed |= count > room;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = send.send(());
    })?;
    Ok((shared, receive))
}

/// Runs `command` until it exits and returns its exit code with bounded stdout
/// and stderr. Stdout follows `stdout_policy`; stderr beyond `stderr_limit` is
/// drained and dropped so the child cannot block on it.
///
/// Only the child's own exit is waited for, up to `deadline`. Once it has
/// exited, the pipes get [`PIPE_GRACE`] to reach end of file and whatever
/// arrived by then is returned, so a background process that inherited a pipe
/// cannot turn a finished command into a timeout.
///
/// The child is killed on timeout, overflow or any other failure. The kill
/// reaches only the direct child: if that is a wrapper, a grandchild it
/// started can outlive this call. The reader threads are detached and end
/// when their pipe closes, which may be after this call returns; that is fine
/// for a one-shot CLI that exits soon after.
pub(crate) fn run_captured(
    command: &mut Command,
    deadline: Duration,
    stdout_policy: StdoutPolicy,
    stderr_limit: usize,
) -> Result<Captured, CaptureError> {
    use std::{io::ErrorKind, thread, time::Instant};

    let start = Instant::now();
    let time_left = || {
        deadline
            .checked_sub(start.elapsed())
            .ok_or(CaptureError::TimedOut)
    };
    let stdout_limit = match stdout_policy {
        StdoutPolicy::Limit(limit) => limit,
        StdoutPolicy::Drop => 0,
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| match error.kind() {
        ErrorKind::NotFound => CaptureError::NotFound,
        _ => CaptureError::CannotRun,
    })?;
    let result = (|| {
        let stdout = child.stdout.take().expect("stdout was piped");
        let stderr = child.stderr.take().expect("stderr was piped");
        let (stdout, stdout_done) =
            drain(stdout, stdout_limit).map_err(|_| CaptureError::CannotRun)?;
        let (stderr, stderr_done) =
            drain(stderr, stderr_limit).map_err(|_| CaptureError::CannotRun)?;
        let check_stdout = || match stdout_policy {
            StdoutPolicy::Limit(_) if kept(&stdout).overflowed => Err(CaptureError::StdoutTooLarge),
            _ => Ok(()),
        };

        // Child exit and stdout are watched together; neither is awaited alone.
        let status = loop {
            time_left()?;
            check_stdout()?;
            if let Some(status) = child.try_wait().map_err(|_| CaptureError::CannotRun)? {
                break status;
            }
            thread::sleep(time_left()?.min(Duration::from_millis(5)));
        };
        // The child has exited, so all it wrote is already in the pipes. A pipe
        // held open elsewhere is not waited for beyond the grace.
        let grace_end = Instant::now() + PIPE_GRACE;
        let _ = stdout_done.recv_timeout(PIPE_GRACE);
        let _ = stderr_done.recv_timeout(grace_end.saturating_duration_since(Instant::now()));
        check_stdout()?;
        let stdout = std::mem::take(&mut kept(&stdout).bytes);
        let stderr = std::mem::take(&mut kept(&stderr).bytes);
        Ok(Captured {
            code: status.code(),
            stdout,
            stderr,
        })
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Instant};

    fn capture(
        script: &'static str,
        deadline: Duration,
        stdout_limit: usize,
        stderr_limit: usize,
    ) -> Result<Captured, CaptureError> {
        capture_with(
            script,
            deadline,
            StdoutPolicy::Limit(stdout_limit),
            stderr_limit,
        )
    }

    fn capture_with(
        script: &'static str,
        deadline: Duration,
        stdout_policy: StdoutPolicy,
        stderr_limit: usize,
    ) -> Result<Captured, CaptureError> {
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            let _ = send.send(run_captured(
                &mut command,
                deadline,
                stdout_policy,
                stderr_limit,
            ));
        });
        receive
            .recv_timeout(Duration::from_secs(5))
            .expect("run_captured did not return within the test timeout")
    }

    #[test]
    fn captured_returns_exit_code_and_both_streams() {
        assert_eq!(
            capture(
                "printf out; printf err >&2; exit 7",
                Duration::from_secs(4),
                4,
                4
            ),
            Ok(Captured {
                code: Some(7),
                stdout: b"out".to_vec(),
                stderr: b"err".to_vec(),
            })
        );
    }

    #[test]
    fn captured_reports_missing_program() {
        let mut command = Command::new("/nonexistent/opos-missing-program");
        assert_eq!(
            run_captured(
                &mut command,
                Duration::from_secs(1),
                StdoutPolicy::Limit(4),
                4
            ),
            Err(CaptureError::NotFound)
        );
    }

    #[test]
    fn captured_reports_a_signal_as_no_exit_code() {
        assert_eq!(
            capture("kill -9 $$", Duration::from_secs(4), 4, 4).map(|captured| captured.code),
            Ok(None)
        );
    }

    #[test]
    fn captured_deadline_applies_to_sleeping_child() {
        assert_eq!(
            capture("exec sleep 4", Duration::from_millis(100), 4, 4),
            Err(CaptureError::TimedOut)
        );
    }

    #[test]
    fn captured_deadline_applies_after_streams_close() {
        assert_eq!(
            capture(
                "exec 1>&- 2>&-; exec sleep 4",
                Duration::from_millis(100),
                4,
                4
            ),
            Err(CaptureError::TimedOut)
        );
    }

    #[test]
    fn captured_rejects_oversized_stdout() {
        assert_eq!(
            capture("printf 12345", Duration::from_secs(4), 4, 4),
            Err(CaptureError::StdoutTooLarge)
        );
    }

    #[test]
    fn captured_rejects_oversized_stdout_while_the_child_still_runs() {
        let started = Instant::now();
        assert_eq!(
            capture("printf 12345; exec sleep 4", Duration::from_secs(3), 4, 4),
            Err(CaptureError::StdoutTooLarge)
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn captured_accepts_stdout_at_limit() {
        assert_eq!(
            capture("printf 1234", Duration::from_secs(4), 4, 4).map(|captured| captured.stdout),
            Ok(b"1234".to_vec())
        );
    }

    #[test]
    fn captured_drop_policy_drains_any_amount_of_stdout() {
        // 200000 bytes is more than a pipe holds, so an undrained pipe would block.
        let script = "i=0; while [ $i -lt 2000 ]; do \
            printf '%0100d' 0; i=$((i+1)); done; printf err >&2; exit 3";
        assert_eq!(
            capture_with(script, Duration::from_secs(4), StdoutPolicy::Drop, 4),
            Ok(Captured {
                code: Some(3),
                stdout: Vec::new(),
                stderr: b"err".to_vec(),
            })
        );
    }

    #[test]
    fn captured_truncates_oversized_stderr_without_blocking() {
        // 200000 bytes is more than a pipe holds, so an undrained pipe would block.
        let script = "i=0; while [ $i -lt 2000 ]; do \
            printf '%0100d' 0 >&2; i=$((i+1)); done; printf done";
        assert_eq!(
            capture(script, Duration::from_secs(4), 4, 8),
            Ok(Captured {
                code: Some(0),
                stdout: b"done".to_vec(),
                stderr: b"00000000".to_vec(),
            })
        );
    }

    #[test]
    fn captured_does_not_wait_for_inherited_stderr() {
        assert_eq!(
            capture(
                "sleep 4 >/dev/null & printf err >&2",
                Duration::from_secs(3),
                4,
                4
            )
            .map(|captured| (captured.code, captured.stderr)),
            Ok((Some(0), b"err".to_vec()))
        );
    }

    #[test]
    fn captured_does_not_wait_for_inherited_stdout() {
        let started = Instant::now();
        assert_eq!(
            capture(
                "sleep 4 2>/dev/null & printf out; printf err >&2",
                Duration::from_secs(3),
                4,
                4
            ),
            Ok(Captured {
                code: Some(0),
                stdout: b"out".to_vec(),
                stderr: b"err".to_vec(),
            })
        );
        // Well short of both the 3 s deadline and the 4 s the pipe stays open.
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn captured_keeps_stderr_when_the_child_exits_near_the_deadline() {
        // The child exits around 200 ms into a 230 ms deadline. Whichever side
        // of the deadline a run lands on, a success must carry the stderr.
        for _ in 0..10 {
            match capture(
                "printf err >&2; sleep 0.2",
                Duration::from_millis(230),
                4,
                4,
            ) {
                Ok(captured) => assert_eq!(captured.stderr, b"err"),
                Err(error) => assert_eq!(error, CaptureError::TimedOut),
            }
        }
    }

    fn run_script(
        script: &'static str,
        deadline: Duration,
        stdout_limit: usize,
    ) -> Result<String, RunnerError> {
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let mut runner = ReadRunner {
                host_reads: true,
                program: "/bin/sh",
                deadline,
                stdout_limit,
            };
            let _ = send.send(runner.run(&["-c", script]));
        });
        receive
            .recv_timeout(Duration::from_secs(1))
            .expect("command runner did not return within the test timeout")
    }

    #[test]
    fn command_deadline_applies_to_sleeping_child() {
        assert_eq!(
            run_script("exec sleep 2", Duration::from_millis(100), 4),
            Err(RunnerError::MissingOrFailed)
        );
    }

    #[test]
    fn command_deadline_applies_after_stdout_closes() {
        assert_eq!(
            run_script("exec 1>&-; exec sleep 2", Duration::from_millis(100), 4),
            Err(RunnerError::MissingOrFailed)
        );
    }

    #[test]
    fn command_deadline_applies_to_inherited_stdout() {
        assert_eq!(
            run_script("sleep 2 & exit 0", Duration::from_millis(100), 4),
            Err(RunnerError::MissingOrFailed)
        );
    }

    #[test]
    fn command_rejects_oversized_stdout() {
        assert_eq!(
            run_script("printf 12345", Duration::from_millis(750), 4),
            Err(RunnerError::MissingOrFailed)
        );
    }

    #[test]
    fn command_accepts_stdout_at_limit() {
        assert_eq!(
            run_script("printf 1234", Duration::from_millis(750), 4),
            Ok("1234".into())
        );
    }
}
