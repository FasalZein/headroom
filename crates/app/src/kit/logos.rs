//! Provider marks: Simple Icons logos (CC0; assets/providers/NOTICE, nominative use of the marks)
//! drawn in `ink` as `rune::Icon` vectors, a monogram for a Provider Simple Icons does not carry.

use headroom_core::ProviderId;
use rune::tok::TextStyle;
use rune::{Color, El, Icon, icon, row, text};

macro_rules! simple {
    ($name:ident, $file:literal) => {
        static $name: Icon = Icon::svg(
            concat!("simple-icons-", $file),
            include_str!(concat!("../../../../assets/providers/", $file, ".svg")),
        );
    };
}

simple!(CLAUDE, "claude");
simple!(OPENAI, "openai");
simple!(COPILOT, "githubcopilot");
simple!(CURSOR, "cursor");
simple!(X, "x");
simple!(OLLAMA, "ollama");
simple!(OPENROUTER, "openrouter");

/// How a Provider is drawn.
#[derive(Clone, Copy, Debug)]
pub enum Mark {
    Logo(&'static Icon),
    /// Up to two initials of the Provider name.
    Monogram,
}

/// The mark of a Provider. Codex is OpenAI's, Grok is xAI's on X (the mockups use the X mark),
/// Cursor keeps its mark after the Grok Build rename.
pub fn mark(p: ProviderId) -> Mark {
    match p {
        ProviderId::Claude => Mark::Logo(&CLAUDE),
        ProviderId::Codex => Mark::Logo(&OPENAI),
        ProviderId::Copilot => Mark::Logo(&COPILOT),
        ProviderId::Cursor => Mark::Logo(&CURSOR),
        ProviderId::Grok => Mark::Logo(&X),
        ProviderId::Ollama => Mark::Logo(&OLLAMA),
        ProviderId::OpenRouter => Mark::Logo(&OPENROUTER),
        ProviderId::Zai | ProviderId::Amp | ProviderId::Muse | ProviderId::OpenCode | ProviderId::Devin => {
            Mark::Monogram
        }
    }
}

/// The provider badge: the logo, or a monogram in a rounded square, `size` points, in `color`.
pub fn provider_badge(p: ProviderId, size: f32, color: Color) -> El {
    match mark(p) {
        Mark::Logo(i) => icon(i, size).color(color).label(p.name()),
        Mark::Monogram => {
            let initials: String = p
                .name()
                .split_whitespace()
                .filter_map(|w| w.chars().next())
                .take(2)
                .collect();
            row()
                .size(size, size)
                .radius(size / 4.0)
                .border(1.2, color)
                .center()
                .label(p.name())
                .child(
                    text(initials)
                        .font(TextStyle::new(
                            size * if p.name().contains(' ') { 0.46 } else { 0.6 },
                            700.0,
                        ))
                        .color(color),
                )
        }
    }
}
