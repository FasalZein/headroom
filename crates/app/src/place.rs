//! Where the tray popup opens.

/// An axis-aligned rectangle in physical desktop pixels (top-left origin; x and y may be negative,
/// as on a display arranged left of or above the main one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// From \`[x, y, width, height]\`, the form \`Tray::rect()\` returns.
    pub fn from_xywh([x, y, w, h]: [i32; 4]) -> Self {
        Self { x, y, w, h }
    }

    fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.w)
    }

    fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.h)
    }

    fn centre(self) -> (i64, i64) {
        (
            i64::from(self.x) + i64::from(self.w) / 2,
            i64::from(self.y) + i64::from(self.h) / 2,
        )
    }

    fn contains(self, (px, py): (i64, i64)) -> bool {
        (i64::from(self.x)..self.right()).contains(&px) && (i64::from(self.y)..self.bottom()).contains(&py)
    }
}

/// Which side of the tray icon the popup opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Under the icon (a top menu bar or panel).
    Below,
    /// Over the icon (a bottom taskbar, as on Windows by default).
    Above,
}

/// The popup's top-left in physical desktop pixels and the side of the icon it opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub origin: (i32, i32),
    pub side: Side,
}

/// The display whose bounds hold the centre of the tray icon, if any.
pub fn display_of(icon: Rect, displays: &[Rect]) -> Option<Rect> {
    displays.iter().copied().find(|d| d.contains(icon.centre()))
}

/// Places a popup of \`popup\` = (width, height) pixels next to the tray icon, \`gap\` pixels away,
/// inside \`display\`: centred on the icon horizontally and moved left or right only as far as the
/// display's edges need; below the icon when it fits there, else above it, else as near the icon
/// as the display allows. A popup larger than the display is pinned to its top-left.
pub fn near_icon(icon: Rect, display: Rect, popup: (i32, i32), gap: i32) -> Placement {
    let (pw, ph) = (i64::from(popup.0), i64::from(popup.1));
    let gap = i64::from(gap);
    let (dx, dy) = (i64::from(display.x), i64::from(display.y));
    let left = (icon.centre().0 - pw / 2).min(display.right() - pw).max(dx);
    let below = icon.bottom() + gap;
    let above = i64::from(icon.y) - gap - ph;
    let (top, side) = if below + ph <= display.bottom() {
        (below, Side::Below)
    } else if above >= dy {
        (above, Side::Above)
    } else if display.bottom() - icon.bottom() >= i64::from(icon.y) - dy {
        ((display.bottom() - ph).max(dy), Side::Below)
    } else {
        (dy, Side::Above)
    };
    Placement {
        origin: (clamp_i32(left), clamp_i32(top)),
        side,
    }
}

/// Below the icon and centred on it, with no display bounds known.
pub fn below_icon(icon: Rect, popup_width: i32, gap: i32) -> (i32, i32) {
    let left = icon.centre().0 - i64::from(popup_width) / 2;
    (clamp_i32(left), clamp_i32(icon.bottom() + i64::from(gap)))
}

fn clamp_i32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::{Rect, Side, display_of, near_icon};
    use hegel::TestCase;
    use hegel::generators as gs;

    /// A display anywhere on a multi-display desktop (negative origins included), a tray icon
    /// inside it, a popup no larger than the display at a common scale, and the gap.
    fn draw_case(tc: &TestCase) -> (Rect, Rect, (i32, i32), i32) {
        let display = Rect {
            x: tc.draw(gs::integers::<i32>().min_value(-20_000).max_value(20_000)),
            y: tc.draw(gs::integers::<i32>().min_value(-10_000).max_value(10_000)),
            w: tc.draw(gs::integers::<i32>().min_value(800).max_value(8_000)),
            h: tc.draw(gs::integers::<i32>().min_value(600).max_value(5_000)),
        };
        let iw = tc.draw(gs::integers::<i32>().min_value(1).max_value(200));
        let ih = tc.draw(gs::integers::<i32>().min_value(1).max_value(200));
        let icon = Rect {
            x: tc.draw(
                gs::integers::<i32>()
                    .min_value(display.x)
                    .max_value(display.x + display.w - iw),
            ),
            y: tc.draw(
                gs::integers::<i32>()
                    .min_value(display.y)
                    .max_value(display.y + display.h - ih),
            ),
            w: iw,
            h: ih,
        };
        let scale = tc.draw(gs::sampled_from(vec![1.0f32, 1.25, 1.5, 2.0, 3.0]));
        let pw = ((360.0 * scale).round() as i32).min(display.w);
        let ph = tc.draw(gs::integers::<i32>().min_value(1).max_value(display.h));
        let gap = (4.0 * scale).round() as i32;
        (display, icon, (pw, ph), gap)
    }

    // Requirement (story 4; review note 6): the popup lies fully inside the display that holds
    // the tray icon, on any display position (negative x left of the main display) and near any
    // edge.
    #[hegel::test(test_cases = 2000)]
    fn popup_stays_inside_the_icons_display(tc: TestCase) {
        let (d, icon, (pw, ph), gap) = draw_case(&tc);
        let p = near_icon(icon, d, (pw, ph), gap);
        let (l, t) = p.origin;
        assert!(
            l >= d.x && l + pw <= d.x + d.w,
            "{p:?} {pw}x{ph} leaves {d:?} horizontally"
        );
        assert!(
            t >= d.y && t + ph <= d.y + d.h,
            "{p:?} {pw}x{ph} leaves {d:?} vertically"
        );
    }

    // Requirement (story 4): with room below the icon, the popup opens just below it.
    #[hegel::test(test_cases = 2000)]
    fn popup_opens_just_below_icon_when_it_fits(tc: TestCase) {
        let (d, icon, (pw, ph), gap) = draw_case(&tc);
        let fits_below = icon.y + icon.h + gap + ph <= d.y + d.h;
        let p = near_icon(icon, d, (pw, ph), gap);
        if fits_below {
            assert_eq!(
                (p.side, p.origin.1),
                (Side::Below, icon.y + icon.h + gap),
                "{d:?} {icon:?}"
            );
        }
    }

    // Requirement (review note 6c): with no room below (a bottom taskbar), the popup opens just
    // above the icon.
    #[hegel::test(test_cases = 2000)]
    fn popup_opens_just_above_icon_without_room_below(tc: TestCase) {
        let (d, icon, (pw, ph), gap) = draw_case(&tc);
        let fits_below = icon.y + icon.h + gap + ph <= d.y + d.h;
        let fits_above = icon.y - gap - ph >= d.y;
        let p = near_icon(icon, d, (pw, ph), gap);
        if !fits_below && fits_above {
            assert_eq!((p.side, p.origin.1 + ph), (Side::Above, icon.y - gap), "{d:?} {icon:?}");
        }
    }

    // Requirement (story 4; near_icon contract): the popup is centred on the icon, and moved left
    // or right only as far as the display's edges need: centred when that fits, else flush with
    // the edge it would cross.
    #[hegel::test(test_cases = 2000)]
    fn popup_is_centred_on_icon_and_moved_only_as_far_as_the_edges_need(tc: TestCase) {
        let (d, icon, (pw, ph), gap) = draw_case(&tc);
        let centred = icon.x + icon.w / 2 - pw / 2;
        let expected = if centred < d.x {
            d.x
        } else if centred + pw > d.x + d.w {
            d.x + d.w - pw
        } else {
            centred
        };
        let p = near_icon(icon, d, (pw, ph), gap);
        assert_eq!(p.origin.0, expected, "{d:?} {icon:?} {pw}");
    }

    // Requirement (near_icon contract): when the popup fits neither below nor above the icon, it
    // opens as near the icon as the display allows, on the side with more room (below on a tie):
    // flush with the display's bottom when below, its top when above.
    #[hegel::test(test_cases = 2000)]
    fn popup_opens_on_the_roomier_side_when_it_fits_neither(tc: TestCase) {
        let (d, icon, (pw, ph), gap) = draw_case(&tc);
        let fits_below = icon.y + icon.h + gap + ph <= d.y + d.h;
        let fits_above = icon.y - gap - ph >= d.y;
        let p = near_icon(icon, d, (pw, ph), gap);
        if !fits_below && !fits_above {
            let room_below = (d.y + d.h) - (icon.y + icon.h);
            let room_above = icon.y - d.y;
            let expected = if room_below >= room_above {
                (Side::Below, d.y + d.h - ph)
            } else {
                (Side::Above, d.y)
            };
            assert_eq!((p.side, p.origin.1), expected, "{d:?} {icon:?} {ph}");
        }
    }

    // display_of picks a display that holds the icon's centre, and finds one whenever one does.
    #[hegel::test(test_cases = 1000)]
    fn display_of_returns_the_display_holding_the_icon_centre(tc: TestCase) {
        let displays: Vec<Rect> = tc
            .draw(gs::vecs(gs::tuples4(
                gs::integers::<i32>().min_value(-5_000).max_value(5_000),
                gs::integers::<i32>().min_value(-5_000).max_value(5_000),
                gs::integers::<i32>().min_value(1).max_value(5_000),
                gs::integers::<i32>().min_value(1).max_value(5_000),
            )))
            .into_iter()
            .map(|(x, y, w, h)| Rect { x, y, w, h })
            .collect();
        let icon = Rect {
            x: tc.draw(gs::integers::<i32>().min_value(-10_000).max_value(10_000)),
            y: tc.draw(gs::integers::<i32>().min_value(-10_000).max_value(10_000)),
            w: 22,
            h: 22,
        };
        let (cx, cy) = (icon.x + 11, icon.y + 11);
        let holds = |d: &Rect| (d.x..d.x + d.w).contains(&cx) && (d.y..d.y + d.h).contains(&cy);
        match display_of(icon, &displays) {
            Some(d) => assert!(holds(&d), "{d:?} does not hold ({cx}, {cy})"),
            None => assert!(!displays.iter().any(holds), "a display holds ({cx}, {cy})"),
        }
    }
}
