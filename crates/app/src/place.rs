//! Where the tray popup opens.

/// The popup's top-left in physical desktop pixels: horizontally centred under the tray icon
/// (`rect` = `[x, y, width, height]` from `Tray::rect()`), just below it, never left of x = 0.
/// `popup_width` is in points; `scale` is device pixels per point.
pub fn under_icon(rect: [i32; 4], popup_width: f32, scale: f32) -> (i32, i32) {
    let [x, y, w, h] = rect;
    let half = (popup_width * scale / 2.0).round() as i64;
    let center = i64::from(x) + i64::from(w) / 2;
    let left = (center - half).max(0);
    let top = i64::from(y) + i64::from(h) + (4.0 * scale).round() as i64;
    (clamp_i32(left), clamp_i32(top))
}

fn clamp_i32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::under_icon;
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (story 4): the popup opens just below the icon, centred on it, never off the
    // left screen edge.
    #[hegel::test]
    fn popup_opens_below_icon_centred_and_on_screen(tc: TestCase) {
        let x = tc.draw(gs::integers::<i32>().min_value(0).max_value(20_000));
        let y = tc.draw(gs::integers::<i32>().min_value(0).max_value(200));
        let w = tc.draw(gs::integers::<i32>().min_value(1).max_value(200));
        let h = tc.draw(gs::integers::<i32>().min_value(1).max_value(200));
        let scale = tc.draw(gs::sampled_from(vec![1.0f32, 1.25, 1.5, 2.0, 3.0]));
        let width = 360.0f32;
        let (left, top) = under_icon([x, y, w, h], width, scale);
        assert!(left >= 0);
        assert!(top >= y + h, "popup top {top} overlaps the icon ending at {}", y + h);
        let popup_px = (width * scale).round() as i32;
        let centre = x + w / 2;
        if centre > popup_px / 2 {
            assert!(
                (left + popup_px / 2 - centre).abs() <= 1,
                "left {left} not centred on {centre}"
            );
        }
    }
}
