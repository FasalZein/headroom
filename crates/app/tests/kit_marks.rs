//! Kit icons and provider marks: every vector resolves its viewBox, and every provider logo paints in
//! the element's colour (`currentColor`), so it tints to `ink` in light and dark (docs/design.md:
//! "Provider logos render in ink").

use headroom::kit::gallery::PROVIDERS;
use headroom::kit::{Mark, UiIcon, mark};

#[test]
fn every_provider_logo_resolves_and_tints_to_ink() {
    for p in PROVIDERS {
        if let Mark::Logo(i) = mark(p) {
            assert!(i.view_box().is_some(), "{}: logo viewBox does not resolve", p.name());
            assert!(
                i.body.contains("fill=\"currentColor\""),
                "{}: logo paints its own colour, not ink",
                p.name()
            );
        }
    }
}

#[test]
fn every_ui_icon_resolves() {
    for i in UiIcon::ALL {
        assert!(i.vector().view_box().is_some(), "{i:?}: icon viewBox does not resolve");
    }
}
