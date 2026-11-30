use crate::{profile::Key, usb::Session};
use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};
pub fn play(
    session: &Session,
    path: &Path,
    keys: &[Key],
    rgb: [u8; 3],
    stop: &AtomicBool,
    on_frame: impl Fn(&[u8; 512]),
) -> Result<()> {
    let mut decoder = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-vn", "-f", "s16le", "-ac", "1", "-ar", "22050", "pipe:1"])
        .stdout(Stdio::piped())
        .spawn()
        .context("Для воспроизведения требуется FFmpeg")?;
    let result = (|| -> Result<()> {
        let mut player = Command::new("ffplay")
            .args([
                "-loglevel",
                "error",
                "-nodisp",
                "-autoexit",
                "-f",
                "s16le",
                "-ar",
                "22050",
                "-i",
                "pipe:0",
            ])
            .stdin(Stdio::piped())
            .spawn()
            .context("Требуется ffplay")?;
        let played = (|| -> Result<()> {
            let mut input = decoder.stdout.take().unwrap();
            let mut audio = player.stdin.take().unwrap();
            let left = keys.iter().map(|k| k.x).fold(f64::MAX, f64::min);
            let width = keys.iter().map(|k| k.x - left).fold(1., f64::max);
            let mut buf = [0; 16384];
            while !stop.load(Ordering::Relaxed) {
                let mut len = 0;
                while len < buf.len() {
                    let n = input.read(&mut buf[len..])?;
                    if n == 0 {
                        break;
                    }
                    len += n;
                }
                if len < 2 {
                    break;
                }
                audio.write_all(&buf[..len])?;
                let samples: Vec<_> = buf[..len]
                    .chunks_exact(2)
                    .take(512)
                    .map(|p| f64::from(i16::from_le_bytes([p[0], p[1]])) / 32768.)
                    .collect();
                let mut bands = [0.; 24];
                for (i, b) in bands.iter_mut().enumerate() {
                    let freq = 60. * (1.22_f64).powi(i as i32);
                    let mut re = 0.;
                    let mut im = 0.;
                    for (j, s) in samples.iter().enumerate() {
                        let phase = std::f64::consts::TAU * freq * j as f64 / 22050.;
                        re += s * phase.cos();
                        im += s * phase.sin()
                    }
                    *b = (8. * re.hypot(im) / samples.len() as f64).sqrt().min(1.)
                }
                let mut frame = [0; 512];
                for (k, dst) in keys.iter().zip(frame.chunks_exact_mut(4)) {
                    let level = bands[((k.x - left) / width * 23.).round() as usize];
                    dst[0] = k.led;
                    for i in 0..3 {
                        dst[i + 1] = (f64::from(rgb[i]) * level) as u8
                    }
                }
                session.live(&frame)?;
                on_frame(&frame);
            }
            Ok(())
        })();
        if played.is_err() || stop.load(Ordering::Relaxed) {
            let _ = player.kill();
        }
        let status = player.wait()?;
        played?;
        ensure!(
            status.success() || stop.load(Ordering::Relaxed),
            "Ошибка воспроизведения"
        );
        Ok(())
    })();
    if result.is_err() || stop.load(Ordering::Relaxed) {
        let _ = decoder.kill();
    }
    let status = decoder.wait()?;
    result?;
    ensure!(
        status.success() || stop.load(Ordering::Relaxed),
        "Ошибка декодирования аудио"
    );
    Ok(())
}
