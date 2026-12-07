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
