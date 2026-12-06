//! Display preferences from OpenUsage parity (docs/spec.md, Display preferences): how limit rows
//! show their reset and amount, the popup's Default Tab, Privacy Mode and Unify Accounts. Stored
//! in the state store's `display_prefs` table (migration 13).

use crate::ProviderId;

/// How a limit row shows its Window Reset (OpenUsage `ResetDisplayMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResetDisplay {
    /// "4h 12m" (OpenUsage relative, its default).
    #[default]
    Countdown,
    /// "14:05", "Thu 09:00", "Dec 19" (OpenUsage absolute).
    ExactTime,
}

impl ResetDisplay {
    pub fn toggled(self) -> Self {
        match self {
            Self::Countdown => Self::ExactTime,
            Self::ExactTime => Self::Countdown,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Countdown => "countdown",
            Self::ExactTime => "exact_time",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        [Self::Countdown, Self::ExactTime].into_iter().find(|v| v.key() == key)
    }
}

/// Whether a limit row's amount is what was used or what is left (OpenUsage `WidgetDisplayMode`;
/// its stored default is `remaining`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AmountDisplay {
    Used,
    #[default]
    Left,
}

impl AmountDisplay {
    pub fn toggled(self) -> Self {
        match self {
            Self::Used => Self::Left,
            Self::Left => Self::Used,
        }
    }
    /// The word after an amount: "used" or "left".
    pub fn word(self) -> &'static str {
        match self {
            Self::Used => "used",
            Self::Left => "left",
        }
    }
    pub fn key(self) -> &'static str {
        self.word()
    }
    pub fn from_key(key: &str) -> Option<Self> {
        [Self::Used, Self::Left].into_iter().find(|v| v.key() == key)
    }
}

/// The tab the popup opens on (OpenUsage Default Tab, Priority by default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DefaultTab {
    #[default]
    Priority,
    AllUsage,
}

impl DefaultTab {
    pub fn key(self) -> &'static str {
        match self {
            Self::Priority => "priority",
            Self::AllUsage => "all_usage",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        [Self::Priority, Self::AllUsage].into_iter().find(|v| v.key() == key)
    }
}

/// Unify Accounts, per Provider: only Claude and Codex (ChatGPT) can be unified (OpenUsage
/// `ProviderKind.unifiable`), so the type holds exactly those two switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unify {
    pub claude: bool,
    pub codex: bool,
}

impl Unify {
    /// The Providers whose Accounts can be unified, in Settings order.
    pub const PROVIDERS: [ProviderId; 2] = [ProviderId::Claude, ProviderId::Codex];

    pub fn unifies(self, provider: ProviderId) -> bool {
        match provider {
            ProviderId::Claude => self.claude,
            ProviderId::Codex => self.codex,
            _ => false,
        }
    }

    /// Sets the switch of `provider`; false for a Provider that cannot be unified.
    pub fn set(&mut self, provider: ProviderId, on: bool) -> bool {
        match provider {
            ProviderId::Claude => self.claude = on,
            ProviderId::Codex => self.codex = on,
            _ => return false,
        }
        true
    }
}

/// Every display preference; the defaults are OpenUsage's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayPrefs {
    pub reset: ResetDisplay,
    pub amount: AmountDisplay,
    pub default_tab: DefaultTab,
    /// Privacy Mode: names and e-mails are redacted while the screen is shared (docs/spec.md).
    pub privacy_mode: bool,
    pub unify: Unify,
}
