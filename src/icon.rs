use crate::config::Config;
use crate::pace::Level;

pub const SIZE: u32 = 32;

/// Ring color for a given utilization (percent used); gray on error.
fn color(util: Option<f64>, cfg: &Config) -> [u8; 4] {
    match util {
        None => [128, 128, 128, 255],
        Some(u) if u >= cfg.icon_red_at as f64 => [239, 68, 68, 255],
        Some(u) if u >= cfg.icon_yellow_at as f64 => [245, 158, 11, 255],
        Some(_) => [16, 185, 129, 255],
    }
}

/// Weekly pace marker, in pixels relative to the center of the 32×32 icon.
/// Leave a transparent gap between each silhouette and the usage ring.
fn pace_pixel(level: Level, dx: f64, dy: f64, radius: f64) -> Option<[u8; 4]> {
    match level {
        Level::OnPace => (radius <= 8.0).then_some([16, 185, 129, 255]),
        Level::Ahead => {
            // Upright triangle with the bottom corners clipped clear of the ring.
            let half_width = (dy + 8.6) * 0.56;
            (dy < 6.0 && dx.abs() <= half_width && radius <= 8.6).then_some([255, 203, 5, 255])
        }
        Level::Over => {
            // Both diagonals of the X stay visible at 16×16.
            let diagonal = (dx.abs() - dy.abs()).abs();
            (diagonal <= 2.5 && radius <= 8.2).then_some([230, 34, 58, 255])
        }
    }
}

/// 32×32 RGBA donut chart, filled clockwise from 12 o'clock by `util`
/// percent. `None` renders a full gray ring (error state). `pace` adds a
/// circle, triangle or X for the weekly pace.
pub fn rgba(util: Option<f64>, pace: Option<Level>, cfg: &Config) -> Vec<u8> {
    let mut buf = vec![0u8; (SIZE * SIZE * 4) as usize];
    let c = (SIZE as f64 - 1.0) / 2.0;
    let pace = pace.filter(|_| cfg.icon_pace_dot && util.is_some());
    let r_out = 15.0;
    let r_in = if pace.is_some() { 10.0 } else { 6.5 };
    let frac = util.unwrap_or(100.0).clamp(0.0, 100.0) / 100.0;
    let fill = color(util, cfg);
    let track = [128u8, 128, 128, 170];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f64 - c;
            let dy = y as f64 - c;
            let d = (dx * dx + dy * dy).sqrt();
            let i = ((y * SIZE + x) * 4) as usize;
            if d < r_in {
                if let Some(px) = pace.and_then(|level| pace_pixel(level, dx, dy, d)) {
                    buf[i..i + 4].copy_from_slice(&px);
                }
                continue;
            }
            if d > r_out {
                continue;
            }
            // Angle from 12 o'clock, clockwise, in 0..TAU.
            let mut ang = dx.atan2(-dy);
            if ang < 0.0 {
                ang += std::f64::consts::TAU;
            }
            let px = if frac > 0.0 && ang <= frac * std::f64::consts::TAU {
                fill
            } else {
                track
            };
            buf[i..i + 4].copy_from_slice(&px);
        }
    }
    buf
}

#[cfg(windows)]
pub fn make(util: Option<f64>, pace: Option<Level>, cfg: &Config) -> tray_icon::Icon {
    tray_icon::Icon::from_rgba(rgba(util, pace, cfg), SIZE, SIZE)
        .expect("failed to build tray icon")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colored_pixels(util: Option<f64>) -> (usize, usize) {
        let cfg = Config::default();
        let buf = rgba(util, None, &cfg);
        let mut fill = 0;
        let mut track = 0;
        for px in buf.chunks(4) {
            match px[3] {
                255 => fill += 1,
                170 => track += 1,
                _ => {}
            }
        }
        (fill, track)
    }

    #[test]
    fn buffer_has_expected_size() {
        let cfg = Config::default();
        assert_eq!(
            rgba(Some(50.0), None, &cfg).len(),
            (SIZE * SIZE * 4) as usize
        );
    }

    #[test]
    fn fill_grows_with_utilization() {
        let (f0, t0) = colored_pixels(Some(0.0));
        let (f50, _) = colored_pixels(Some(50.0));
        let (f100, t100) = colored_pixels(Some(100.0));
        assert_eq!(f0, 0);
        assert!(t0 > 0);
        assert!(f50 > 0 && f50 < f100);
        assert_eq!(t100, 0);
        // 50% should fill roughly half the ring.
        let ratio = f50 as f64 / f100 as f64;
        assert!((0.4..=0.6).contains(&ratio), "ratio was {ratio}");
    }

    #[test]
    fn error_state_is_full_gray_ring() {
        let cfg = Config::default();
        let buf = rgba(None, Some(Level::Over), &cfg);
        assert!(buf.chunks(4).any(|p| p == [128, 128, 128, 255]));
        assert_eq!(buf, rgba(None, None, &cfg));
        assert_tray_pixel(&buf, 8, 8, [0; 4]);
    }

    // Check the entire 2×2 source block for one pixel of the 16×16 tray icon.
    fn assert_tray_pixel(buf: &[u8], x: usize, y: usize, expected: [u8; 4]) {
        for row in 2 * y..2 * y + 2 {
            for col in 2 * x..2 * x + 2 {
                let i = (row * SIZE as usize + col) * 4;
                assert_eq!(&buf[i..i + 4], &expected, "tray pixel ({x}, {y})");
            }
        }
    }

    #[test]
    fn weekly_markers_have_distinct_shapes_at_tray_size() {
        let cfg = Config::default();
        let render = |level| rgba(Some(52.0), Some(level), &cfg);
        let circle = render(Level::OnPace);
        let triangle = render(Level::Ahead);
        let cross = render(Level::Over);
        let green = [16, 185, 129, 255];
        let yellow = [255, 203, 5, 255];
        let red = [230, 34, 58, 255];
        let clear = [0; 4];

        assert_tray_pixel(&circle, 4, 7, green);
        assert_tray_pixel(&circle, 11, 7, green);
        assert_tray_pixel(&triangle, 5, 5, clear);
        assert_tray_pixel(&triangle, 7, 5, yellow);
        assert_tray_pixel(&triangle, 5, 10, yellow);
        assert_tray_pixel(&triangle, 10, 10, yellow);
        assert_tray_pixel(&cross, 7, 5, clear);
        assert_tray_pixel(&cross, 7, 7, red);
        for (x, y) in [(5, 5), (10, 5), (5, 10), (10, 10)] {
            assert_tray_pixel(&cross, x, y, red);
        }
        for icon in [&circle, &triangle, &cross] {
            assert_tray_pixel(icon, 8, 3, clear);
            assert_tray_pixel(icon, 8, 1, green);
        }
    }

    #[test]
    fn disabled_or_missing_pace_keeps_the_original_ring() {
        let mut cfg = Config::default();
        let plain = rgba(Some(52.0), None, &cfg);
        assert_tray_pixel(&plain, 8, 8, [0; 4]);
        assert_tray_pixel(&plain, 8, 3, [16, 185, 129, 255]);
        cfg.icon_pace_dot = false;
        assert_eq!(rgba(Some(52.0), Some(Level::Ahead), &cfg), plain);
    }
}
