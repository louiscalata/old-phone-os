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

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_bounded(
    command: &mut Command,
    deadline: Duration,
    stdout_limit: usize,
) -> std::io::Result<Vec<u8>> {
    use std::{
        io::{self, Read},
        os::fd::{AsFd, AsRawFd},
        os::raw::c_int,
        thread,
        time::Instant,
    };

    const F_GETFL: c_int = 3;
    const F_SETFL: c_int = 4;
    #[cfg(target_os = "linux")]
    const O_NONBLOCK: c_int = 0x800;
    #[cfg(target_os = "macos")]
    const O_NONBLOCK: c_int = 0x0004;
    extern "C" {
        fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
    }

    let start = Instant::now();
    let time_left = || {
        deadline
            .checked_sub(start.elapsed())
            .ok_or(io::ErrorKind::TimedOut)
    };
    let pause = || {
        thread::sleep(time_left()?.min(Duration::from_millis(5)));
        Ok::<_, io::ErrorKind>(())
    };
    let mut child = command.spawn()?;
    let result = (|| {
        let mut stdout = child.stdout.take().expect("stdout was piped");
        let fd = stdout.as_fd();
        // The pipe stays open for both calls, and F_SETFL takes an int flag mask.
        let flags = unsafe { fcntl(fd.as_raw_fd(), F_GETFL) };
        if flags < 0 || unsafe { fcntl(fd.as_raw_fd(), F_SETFL, flags | O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }

        let mut output = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            time_left()?;
            // Read one byte past the remaining budget to distinguish an exact fit from overflow.
            let remaining = stdout_limit - output.len();
            let count = remaining.saturating_add(1).min(buffer.len());
            match stdout.read(&mut buffer[..count]) {
                Ok(0) => break,
                Ok(n) if n > remaining => {
                    return Err(io::Error::other("command stdout limit exceeded"));
                }
                Ok(n) => output.extend_from_slice(&buffer[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => pause()?,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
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
            pause()?;
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn run_bounded(_: &mut Command, _: Duration, _: usize) -> std::io::Result<Vec<u8>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};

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
