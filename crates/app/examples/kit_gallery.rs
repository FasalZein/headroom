//! The Headroom kit gallery (every primitive, every state, light beside dark).
//! Offscreen, no window: `cargo run -p headroom --example kit_gallery -- --snap gallery.png --size 1240x1240`.

use rune::{App, AppSpec, Cx, El};

fn view(_: &(), _: &mut Cx<()>) -> El {
    headroom::kit::gallery::view()
}

fn main() {
    App::new(AppSpec {
        fonts: &headroom::hairline::FONTS,
        ..AppSpec::new("Headroom kit", (1240.0, 1240.0), || (), view)
    })
    .run();
}
