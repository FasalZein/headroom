//! The Headroom kit: Hairline (docs/design.md) controls on Rune. Icons are `rune::Icon` vectors
//! (`rune_kit::glyphs` first, Lucide otherwise), provider marks Simple Icons vectors drawn in `ink`.
//! Colours come only from `hairline::Ink`; type from `hairline::ty`. AGENTS.md "Kit" maps each
//! primitive to the rune-kit piece it stands for.

pub mod controls;
pub mod gallery;
pub mod icons;
pub mod logos;

pub use controls::*;
pub use icons::{UiIcon, glyph};
pub use logos::{Mark, mark, provider_badge};
