// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

pub mod battery;
pub mod brightness;
pub mod history;
pub mod network;
pub mod read;

pub const UPDATES_UNAVAILABLE: &str = "Not available until a verified installer path exists.";
/// Louis: is the rightmost/active-screen top-right entry rule correct in every posture?
pub const ENTRY_RULE_CONFIRMED: bool = false;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Network,
    Display,
    Power,
    Status,
    About,
    Updates,
    History,
}
impl Screen {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "network" => Self::Network,
            "display" => Self::Display,
            "power" => Self::Power,
            "status" => Self::Status,
            "about" => Self::About,
            "updates" => Self::Updates,
            "history" => Self::History,
            _ => return None,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenId(pub u8);
#[derive(Debug, Clone, Copy)]
pub enum Posture {
    SingleActive { screen: ScreenId },
    DualOpen { rightmost: ScreenId },
    LidClosed,
    Peek,
    Unknown,
}
#[derive(Debug, PartialEq, Eq)]
pub enum EntryPlacement {
    TopRightOf(ScreenId),
    Unavailable(&'static str),
}
pub fn entry(posture: Posture) -> EntryPlacement {
    match posture {
        Posture::SingleActive { screen } => EntryPlacement::TopRightOf(screen),
        Posture::DualOpen { rightmost } => EntryPlacement::TopRightOf(rightmost),
        Posture::LidClosed => EntryPlacement::Unavailable("Lid closed."),
        Posture::Peek => EntryPlacement::Unavailable("Peek is unobserved."),
        Posture::Unknown => EntryPlacement::Unavailable("Active screen unknown."),
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability<T> {
    Available(T),
    Unavailable(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AboutInfo {
    pub name: String,
    pub version: String,
    pub build_id: String,
    pub revision: String,
    pub source_date_epoch: u64,
    pub repository_url: String,
    pub drift: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewModel {
    pub screen: Screen,
    pub lines: Vec<String>,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entry_rules() {
        assert!(!std::hint::black_box(ENTRY_RULE_CONFIRMED));
        assert_eq!(
            entry(Posture::SingleActive {
                screen: ScreenId(0)
            }),
            EntryPlacement::TopRightOf(ScreenId(0))
        );
        assert_eq!(
            entry(Posture::DualOpen {
                rightmost: ScreenId(1)
            }),
            EntryPlacement::TopRightOf(ScreenId(1))
        );
        for p in [Posture::Unknown, Posture::Peek, Posture::LidClosed] {
            assert!(matches!(entry(p), EntryPlacement::Unavailable(_)));
        }
    }
}
