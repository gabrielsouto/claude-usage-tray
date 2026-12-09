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

/// Center-dot color for the weekly pace.
fn pace_color(level: Level) -> [u8; 4] {
    match level {
        Level::OnPace => [16, 185, 129, 255],
        Level::Ahead => [245, 158, 11, 255],
        Level::Over => [239, 68, 68, 255],
    }
}

/// 32×32 RGBA donut chart, filled clockwise from 12 o'clock by `util`
/// percent. `None` renders a full gray ring (error state). `pace` adds a
/// colored dot in the hole for the weekly pace.
pub fn rgba(util: Option<f64>, pace: Option<Level>, cfg: &Config) -> Vec<u8> {
    let mut buf = vec![0u8; (SIZE * SIZE * 4) as usize];
    let c = (SIZE as f64 - 1.0) / 2.0;
    let (r_out, r_in) = (15.0, 6.5);
    let frac = util.unwrap_or(100.0).clamp(0.0, 100.0) / 100.0;
    let fill = color(util, cfg);
    let track = [128u8, 128, 128, 170];
    let dot = pace
        .filter(|_| cfg.icon_pace_dot && util.is_some())
        .map(pace_color);
    let r_dot = 4.5;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f64 - c;
            let dy = y as f64 - c;
            let d = (dx * dx + dy * dy).sqrt();
            let i = ((y * SIZE + x) * 4) as usize;
            if d <= r_dot {
                if let Some(c) = dot {
                    buf[i..i + 4].copy_from_slice(&c);
                }
                continue;
            }
            if d < r_in || d > r_out {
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
        // No pace dot in the error state.
        let center = ((SIZE / 2) * SIZE + SIZE / 2) as usize * 4;
        assert_eq!(buf[center + 3], 0);
    }

    #[test]
    fn pace_dot_colors() {
        let cfg = Config::default();
        let center = ((SIZE / 2) * SIZE + SIZE / 2) as usize * 4;
        let px = |pace| rgba(Some(30.0), pace, &cfg)[center..center + 4].to_vec();
        assert_eq!(px(None)[3], 0);
        assert_eq!(px(Some(Level::OnPace)), [16, 185, 129, 255]);
        assert_eq!(px(Some(Level::Ahead)), [245, 158, 11, 255]);
        assert_eq!(px(Some(Level::Over)), [239, 68, 68, 255]);
    }
}
