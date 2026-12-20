use crate::{profile::Key, usb::Session};
use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Mutex,
    },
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
        .args(["-nostdin", "-v", "error", "-re", "-i"])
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
                "-probesize",
                "32",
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
        let played = {
            let mut input = decoder.stdout.take().unwrap();
            let mut audio = player.stdin.take().unwrap();
            let left = keys.iter().map(|k| k.x).fold(f64::MAX, f64::min);
            let width = keys.iter().map(|k| k.x - left).fold(1., f64::max);
            // The HID transfer is slower than playback. Keep peaks in a single
            // pending frame so the audio pipe never waits for a USB round trip.
            let peaks = Mutex::new(None::<[f64; 24]>);
            let (ready, frames) = mpsc::sync_channel(1);
            std::thread::scope(|scope| {
                let reader = scope.spawn(|| -> Result<()> {
                    let ready = ready;
                    let mut buf = [0; 1024];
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
                        let levels = spectrum(&buf[..len]);
                        {
                            let mut pending = peaks.lock().unwrap();
                            for (peak, level) in
                                pending.get_or_insert([0.; 24]).iter_mut().zip(levels)
                            {
                                *peak = peak.max(level);
                            }
                        }
                        if let Err(mpsc::TrySendError::Disconnected(_)) = ready.try_send(()) {
                            break;
                        }
                    }
                    Ok(())
                });
                let sent = (|| -> Result<()> {
                    while frames.recv().is_ok() && !stop.load(Ordering::Relaxed) {
                        let Some(bands) = peaks.lock().unwrap().take() else {
                            continue;
                        };
                        let mut frame = [0; 512];
                        for (k, dst) in keys.iter().zip(frame.as_chunks_mut::<4>().0) {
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
                drop(frames);
                let decoded = reader
                    .join()
                    .map_err(|_| anyhow::anyhow!("Поток аудио завершился"))?;
                sent.and(decoded)
            })
        };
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

// Goertzel recurrence for one 512-sample window, including a short final window.
fn spectrum(pcm: &[u8]) -> [f64; 24] {
    let samples = pcm.as_chunks::<2>().0;
    std::array::from_fn(|i| {
        let frequency = 60. * 1.22_f64.powi(i as i32);
        let coefficient = 2. * (std::f64::consts::TAU * frequency / 22050.).cos();
        let (mut prev, mut older) = (0., 0.);
        for &sample in samples {
            let value = f64::from(i16::from_le_bytes(sample)) / 32768.;
            let current = value + coefficient * prev - older;
            older = prev;
            prev = current;
        }
        let power = prev * prev + older * older - coefficient * prev * older;
        (8. * power.max(0.).sqrt() / samples.len() as f64)
            .sqrt()
            .min(1.)
    })
}

#[test]
fn spectrum_detects_transient_at_end_of_window() {
    let mut pcm = [0; 1024];
    assert_eq!(spectrum(&pcm), [0.; 24]);
    pcm[1022..].copy_from_slice(&i16::MAX.to_le_bytes());
    assert!(spectrum(&pcm).iter().all(|v| *v > 0.1));
}
