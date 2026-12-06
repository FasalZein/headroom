//! UI icons: `rune_kit::glyphs` where one exists, else Lucide (ISC, assets/icons/NOTICE) drawn as
//! `rune::Icon` vectors in the element's colour.

use rune::{El, Icon, icon};

macro_rules! lucide {
    ($name:ident, $file:literal) => {
        static $name: Icon = Icon::svg(
            concat!("lucide-", $file),
            include_str!(concat!("../../../../assets/icons/", $file, ".svg")),
        );
    };
}

lucide!(REFRESH, "refresh-cw");
lucide!(SETTINGS, "settings");
lucide!(USERS, "users");
lucide!(BELL, "bell");
lucide!(ELLIPSIS, "ellipsis");
lucide!(GRIP, "grip-vertical");
lucide!(DASHBOARD, "layout-dashboard");
lucide!(SLIDERS, "sliders-horizontal");

/// Every icon the Headroom UI draws. Text glyphs (◉ ↻ ⋯) are not used anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiIcon {
    Refresh,
    Settings,
    Accounts,
    Alerts,
    General,
    More,
    Grip,
    Dashboard,
    Close,
    Plus,
    Minus,
    Check,
    ChevronDown,
    Warning,
    Info,
    External,
    Copy,
}

impl UiIcon {
    pub const ALL: [UiIcon; 17] = [
        UiIcon::Refresh,
        UiIcon::Settings,
        UiIcon::Accounts,
        UiIcon::Alerts,
        UiIcon::General,
        UiIcon::More,
        UiIcon::Grip,
        UiIcon::Dashboard,
        UiIcon::Close,
        UiIcon::Plus,
        UiIcon::Minus,
        UiIcon::Check,
        UiIcon::ChevronDown,
        UiIcon::Warning,
        UiIcon::Info,
        UiIcon::External,
        UiIcon::Copy,
    ];

    pub fn vector(self) -> &'static Icon {
        use rune_kit::glyphs as g;
        match self {
            UiIcon::Refresh => &REFRESH,
            UiIcon::Settings => &SETTINGS,
            UiIcon::Accounts => &USERS,
            UiIcon::Alerts => &BELL,
            UiIcon::General => &SLIDERS,
            UiIcon::More => &ELLIPSIS,
            UiIcon::Grip => &GRIP,
            UiIcon::Dashboard => &DASHBOARD,
            UiIcon::Close => &g::CLOSE,
            UiIcon::Plus => &g::PLUS,
            UiIcon::Minus => &g::MINUS,
            UiIcon::Check => &g::CHECK_SMALL,
            UiIcon::ChevronDown => &g::CHEVRON_DOWN,
            UiIcon::Warning => &g::WARNING,
            UiIcon::Info => &g::INFO,
            UiIcon::External => &g::ARROW_RIGHT,
            UiIcon::Copy => &g::COPY,
        }
    }
}

/// An icon at `size` points in `color`.
pub fn glyph(i: UiIcon, size: f32, color: rune::Color) -> El {
    icon(i.vector(), size).color(color)
}
