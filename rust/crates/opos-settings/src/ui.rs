// SPDX-License-Identifier: GPL-3.0-or-later
//! The Ui layer. It is the only place a [`ClearConfirmed`] token can be made.
use opos_settings_core::ViewModel;

/// Proof that the user explicitly confirmed clearing the GPU Link history.
///
/// The field is private to this module, so only a [`Ui`] defined here can mint
/// one, and the token is consumed by the single clear call it authorises.
#[derive(Debug)]
pub struct ClearConfirmed(());

pub trait Ui {
    fn render(&self, model: &ViewModel) -> String;

    /// Asks the user to confirm clearing the history. The default refuses.
    fn confirm_clear_history(&mut self) -> Option<ClearConfirmed> {
        None
    }
}

fn render_text(model: &ViewModel) -> String {
    format!("{}\n", model.lines.join("\n"))
}

/// Read-only text UI. It never confirms a clear.
pub struct TextUi;
impl Ui for TextUi {
    fn render(&self, model: &ViewModel) -> String {
        render_text(model)
    }
}

/// Non-interactive text UI where the user's own `--confirm` flag is the
/// confirmation.
pub struct FlagTextUi {
    confirm_flag: bool,
}

impl FlagTextUi {
    pub fn new(confirm_flag: bool) -> Self {
        Self { confirm_flag }
    }
}

impl Ui for FlagTextUi {
    fn render(&self, model: &ViewModel) -> String {
        render_text(model)
    }

    fn confirm_clear_history(&mut self) -> Option<ClearConfirmed> {
        self.confirm_flag.then_some(ClearConfirmed(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_confirm_flag_mints_a_token() {
        assert!(TextUi.confirm_clear_history().is_none());
        assert!(FlagTextUi::new(false).confirm_clear_history().is_none());
        assert!(FlagTextUi::new(true).confirm_clear_history().is_some());
    }
}
