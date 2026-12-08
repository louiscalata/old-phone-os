// SPDX-License-Identifier: GPL-3.0-or-later
//! Calls the `opos-linkctl` shim. See `opos_settings_core::history` for the contract.
use crate::read_runner::{run_captured, CaptureError, Captured, StdoutPolicy};
use opos_settings::ClearConfirmed;
use opos_settings_core::history::{
    classify, first_stderr_line, parse_stats, ClearOutcome, DegradedReason, HistoryState,
};
use std::{ffi::OsString, process::Command, time::Duration};

const OUTPUT_LIMIT: usize = 4 * 1024;
const STATS_DEADLINE: Duration = Duration::from_secs(2);
/// A clear returns only once it is durable, so it gets longer.
const CLEAR_DEADLINE: Duration = Duration::from_secs(10);

pub(crate) struct LinkCtl {
    /// `None` when no shim may be consulted (an injected root without `--linkctl`).
    program: Option<OsString>,
}

impl LinkCtl {
    pub(crate) fn new(program: Option<OsString>) -> Self {
        Self { program }
    }

    fn run(
        &self,
        args: &[&str],
        deadline: Duration,
        stdout: StdoutPolicy,
    ) -> Result<Captured, CaptureError> {
        let program = self.program.as_ref().ok_or(CaptureError::NotFound)?;
        let mut command = Command::new(program);
        command.args(args).env("LC_ALL", "C");
        run_captured(&mut command, deadline, stdout, OUTPUT_LIMIT)
    }

    pub(crate) fn stats(&self) -> HistoryState {
        let stdout = StdoutPolicy::Limit(OUTPUT_LIMIT);
        match self.run(&["history", "stats"], STATS_DEADLINE, stdout) {
            Err(CaptureError::NotFound) => HistoryState::NotAvailable,
            Err(error) => HistoryState::Degraded(reason(error)),
            Ok(captured) if captured.code != Some(0) => {
                HistoryState::Degraded(DegradedReason::Exit(captured.code))
            }
            Ok(captured) => match parse_stats(&captured.stdout) {
                Ok(stats) => classify(stats),
                Err(reason) => HistoryState::Degraded(reason),
            },
        }
    }

    /// Clears the history. The token proves the Ui layer got an explicit
    /// confirm, and this is the only place `--confirm` is passed to the shim.
    ///
    /// Only the exit code decides the outcome. Stdout is drained and dropped,
    /// so no amount of it can get a clear killed part-way.
    pub(crate) fn clear(&self, _confirmed: ClearConfirmed) -> ClearOutcome {
        let args = ["history", "clear", "--confirm"];
        match self.run(&args, CLEAR_DEADLINE, StdoutPolicy::Drop) {
            Err(CaptureError::NotFound) => ClearOutcome::NotAvailable,
            Err(error) => ClearOutcome::Unknown(reason(error)),
            Ok(captured) => match captured.code {
                Some(0) => ClearOutcome::Cleared,
                Some(1) => ClearOutcome::StorageError(first_stderr_line(&captured.stderr)),
                Some(2) => ClearOutcome::InternalBug,
                code => ClearOutcome::Unknown(DegradedReason::Exit(code)),
            },
        }
    }
}

fn reason(error: CaptureError) -> DegradedReason {
    match error {
        CaptureError::TimedOut => DegradedReason::TimedOut,
        CaptureError::StdoutTooLarge => DegradedReason::OutputTooLarge,
        CaptureError::NotFound | CaptureError::CannotRun => DegradedReason::CannotRun,
    }
}
