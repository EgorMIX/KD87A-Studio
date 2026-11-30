//! Local LED animation, sampled in physical layout coordinates.
use crate::profile::{color, Key, Map, Rgb};
use std::f64::consts::TAU;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Effect,
    Palette,
    Device,
}

fn wave(phase: f64) -> f64 {
    (phase * TAU).cos() * 0.5 + 0.5
}
fn hue(phase: f64) -> [f64; 3] {
    [0., 4., 2.].map(|shift| (((phase * 6. + shift).rem_euclid(6.) - 3.).abs() - 1.).clamp(0., 1.))
}
pub fn frame(keys: &[Key], settings: &Rgb, time: f64, hit: Option<(u8, f64)>) -> Map<String> {
    let bounds = |coord: fn(&Key) -> f64| {
        keys.iter()
            .map(coord)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                (lo.min(v), hi.max(v))
            })
    };
    let cx = |k: &Key| k.x + k.w / 2.;
    let cy = |k: &Key| k.y + k.h / 2.;
    let (left, right) = bounds(cx);
    let (top, bottom) = bounds(cy);
    let norm = |k: &Key| {
        (
            (cx(k) - left) / (right - left).max(1.),
            (cy(k) - top) / (bottom - top).max(1.),
        )
    };
    let t = time * (0.3 + 0.24 * f64::from(settings.speed));
    // Simulate periodic key presses until the user clicks a key in the preview.
    let demo = keys.get(((t / 1.6).floor() as usize).wrapping_mul(29) % keys.len().max(1));
    let (origin, age) = hit
        .filter(|(_, at)| (time - at) * (0.3 + 0.24 * f64::from(settings.speed)) < 1.6)
        .and_then(|(id, at)| {
            keys.iter().find(|k| k.slot == id).map(|k| {
                (
                    norm(k),
                    (time - at) * (0.3 + 0.24 * f64::from(settings.speed)),
                )
            })
        })
        .unwrap_or_else(|| (demo.map(norm).unwrap_or((0.5, 0.5)), t % 1.6));
    let base = color(&settings.color)
        .unwrap_or([255; 3])
        .map(|v| v as f64 / 255.);
    keys.iter()
        .map(|k| {
            let (x, y) = norm(k);
            let axis = match settings.direction {
                1 => 1. - x,
                2 => y,
                3 => 1. - y,
                _ => x,
            };
            let radius = ((x - 0.5).powi(2) + (y - 0.5).powi(2) * 0.24).sqrt();
            let angle = ((y - 0.5) * 0.5).atan2(x - 0.5) / TAU;
            let dist = ((x - origin.0).powi(2) + ((y - origin.1) * 0.5).powi(2)).sqrt();
            let seed = f64::from(k.led) * 0.618034;
            let phase = match settings.effect {
                8 => t * 0.22,
                12 => angle + t * 0.24,
                6 => seed + t * 0.22,
                _ => axis * 0.7 + t * 0.18,
            };
            let intensity = match settings.effect {
                0 => 0.,
                1 | 6 | 8 => 1.,
                2 => (1. - dist * 12.).max(0.) * (1. - age).max(0.),
                3 => 1. - (1. - dist * 12.).max(0.) * (1. - age).max(0.),
                4 => wave(t * (0.7 + seed.fract()) + seed).powi(10),
                5 => wave(y - x * 0.25 - t + seed.floor() * 0.41).powi(5),
                7 => wave(t * 0.54),
                9 => wave(radius * 2. - t).powi(3),
                10 => wave(axis - t).powi(3),
                11 => wave(2. * axis - t).powi(2),
                12 => wave(angle - t * 0.4).powi(3),
                13 => (1. - (dist - age * 0.85).abs() * 6.).max(0.) * (1. - age * 0.65).max(0.),
                14 => {
                    (1. - (x - origin.0 - age).abs() * 5.).max(0.)
                        * (1. - (y - origin.1).abs() * 3.).max(0.)
                }
                15 => wave(dist * 4. - age * 2.).powi(4) * (1. - age * 0.7).max(0.),
                16 => wave(2. * axis + 0.3 * wave(y + t) - t),
                17 => wave(t + seed.fract() * 0.25).powi(3),
                18 => wave(axis + 0.5 * y - t).powi(3),
                19 => (1. - (axis - wave(t * 0.5)).abs() * 4.).max(0.),
                _ => 0.,
            };
            let rgb = if settings.rainbow || matches!(settings.effect, 6 | 8) {
                hue(phase)
            } else {
                base
            };
            let [r, g, b] = rgb.map(|c| {
                (255. * c * intensity * f64::from(settings.brightness) / 5.).round() as u8
            });
            (k.led, format!("#{r:02x}{g:02x}{b:02x}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::layouts;
    #[test]
    fn all_effects_render_and_dynamic_modes_change() {
        let k = &layouts()["kb"];
        let mut rgb = Rgb::default();
        for mode in 0..20 {
            rgb.effect = mode;
            let a = frame(k, &rgb, 0., None);
            assert_eq!(a.len(), k.len());
            if mode > 1 {
                assert_ne!(a, frame(k, &rgb, 0.55, None), "effect {mode}");
            }
        }
        rgb.brightness = 0;
        assert!(frame(k, &rgb, 1., None).values().all(|v| v == "#000000"));
    }
}
