use crate::profile::*;
use anyhow::{bail, ensure, Context, Result};
use chrono::{Datelike, Local, Timelike};
use hidapi::{HidApi, HidDevice};
use image::{AnimationDecoder, ImageReader};
use std::io::Seek;
use std::os::unix::ffi::OsStrExt;
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
#[derive(Clone, Debug, Default)]
pub struct Device {
    pub model: String,
    pub name: String,
    pub ctrl: PathBuf,
    pub bulk: Option<PathBuf>,
}
pub fn devices() -> Result<Vec<Device>> {
    let mut groups = BTreeMap::new();
    for entry in fs::read_dir("/sys/class/hidraw")?.flatten() {
        let node = entry.path().join("device");
        let Ok(root) = node.canonicalize() else {
            continue;
        };
        let Some(usb) = root.ancestors().find(|p| p.join("idProduct").exists()) else {
            continue;
        };
        let read = |n: &str| {
            fs::read_to_string(usb.join(n))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        if read("idVendor") != "0c45" {
            continue;
        }
        let name = read("product");
        let pid = read("idProduct");
        let model = match (name.as_str(), pid.as_str()) {
            ("DP-KD-87A-000101-GMS" | "DP-KD-87A-000101-GAM", "8009") => "kb",
            ("Numpad", "8006" | "8007") => "pad",
            ("Numpad.", "8006" | "8007") => "padB",
            _ => continue,
        };
        let d = groups.entry(usb.to_owned()).or_insert(Device {
            model: model.into(),
            name,
            ..Default::default()
        });
        let desc = fs::read(node.join("report_descriptor")).unwrap_or_default();
        let path = Path::new("/dev").join(entry.file_name());
        if desc.starts_with(&[6, 19, 255, 9, 1]) && desc.windows(2).any(|s| s == [0xb1, 2]) {
            d.ctrl = path
        } else if desc.starts_with(&[6, 104, 255, 9, 97])
            && desc.windows(3).any(|s| s == [0x96, 0, 16])
        {
            d.bulk = Some(path)
        }
    }
    Ok(groups
        .into_values()
        .filter(|d| !d.ctrl.as_os_str().is_empty())
        .collect())
}
fn open(path: &Path) -> Result<HidDevice> {
    let api = HidApi::new()?;
    match api.open_path(&CString::new(path.as_os_str().as_bytes())?) {
        Ok(h) => Ok(h),
        Err(original) => {
            // The native hidapi backend flattens errno into a string. Check the OS
            // error for the same open operation before offering a permission fix.
            if let Err(err) = fs::OpenOptions::new().read(true).write(true).open(path) {
                if err.kind() == std::io::ErrorKind::PermissionDenied {
                    return Err(crate::access::AccessDenied(path.to_owned()).into());
                }
            }
            Err(original).with_context(|| format!("Не удалось открыть {}", path.display()))
        }
    }
}
pub struct Session {
    ctrl: HidDevice,
    pub device: Device,
}
impl Session {
    pub fn open(d: &Device) -> Result<Self> {
        ensure!(
            devices()?
                .iter()
                .any(|v| v.ctrl == d.ctrl && v.name == d.name && v.bulk == d.bulk),
            "Устройство изменилось. Обновите подключение."
        );
        Ok(Self {
            ctrl: open(&d.ctrl)?,
            device: d.clone(),
        })
    }
    pub fn probe(&self) -> Result<()> {
        self.cmd(24, 0, 0, true)
    }
    fn send(&self, data: &[u8]) -> Result<()> {
        ensure!(data.len() == 64);
        let mut report = [0; 65];
        report[1..].copy_from_slice(data);
        thread::sleep(Duration::from_millis(35));
        self.ctrl.send_feature_report(&report)?;
        Ok(())
    }
    fn recv(&self) -> Result<[u8; 64]> {
        let mut b = [0; 65];
        let n = self.ctrl.get_feature_report(&mut b)?;
        let data = match n {
            64 => &b[..64],
            65 if b[0] == 0 => &b[1..],
            _ => bail!("Неполный ответ HID ({n} байт)"),
        };
        Ok(data.try_into()?)
    }
    fn cmd(&self, c: u8, n: u16, sub: u8, ack: bool) -> Result<()> {
        let mut b = [0; 64];
        b[..3].copy_from_slice(&[4, c, sub]);
        b[8..10].copy_from_slice(&n.to_le_bytes());
        self.send(&b)?;
        if ack {
            self.ack(c)?;
        }
        Ok(())
    }
    fn ack(&self, c: u8) -> Result<()> {
        thread::sleep(Duration::from_millis(35));
        let a = self.recv()?;
        ensure!(
            a[0] == 4 && a[1] == c && a[3] == 1,
            "Команда {c:02X} не подтверждена ({:02X?})",
            &a[..4]
        );
        Ok(())
    }
    fn table(&self, c: u8, data: &[u8], start: u8, finish: bool) -> Result<()> {
        self.cmd(start, 0, 0, true)?;
        self.cmd(c, (data.len() / 64) as u16, 0, true)?;
        for p in data.as_chunks::<64>().0 {
            self.send(p)?
        }
        self.cmd(2, 0, 0, true)?;
        if finish {
            self.cmd(240, 0, 0, c == 35)?
        }
        Ok(())
    }
    pub fn lighting(&self, r: &Rgb) -> Result<()> {
        let mut b = [0; 64];
        b[0] = r.effect;
        b[1..4].copy_from_slice(&color(&r.color)?);
        b[8..12].copy_from_slice(&[r.rainbow as u8, r.brightness, r.speed, r.direction]);
        b[14..16].copy_from_slice(&[170, 85]);
        self.table(19, &b, 24, true)
    }
    pub fn keys(&self, map: &Map<[u8; 4]>, layer: bool) -> Result<()> {
        let mut b = [0; 576];
        for (n, a) in map {
            let off = *n as usize * 4;
            b[off..off + 4].copy_from_slice(a)
        }
        b[574..].copy_from_slice(&[170, 85]);
        self.table(if layer { 39 } else { 17 }, &b, 24, true)
    }
    pub fn palette(&self, map: &Map<String>) -> Result<()> {
        let mut b = [0; 576];
        for (n, c) in map {
            let off = *n as usize * 4;
            b[off] = *n;
            b[off + 1..off + 4].copy_from_slice(&color(c)?)
        }
        b[574..].copy_from_slice(&[170, 85]);
        self.table(19, &custom_lighting_mode(), 24, true)?;
        self.table(35, &b, 24, true)?;
        let stored = self.led_frame()?;
        for (led, actual) in stored {
            let expected = map.get(&led).map(String::as_str).unwrap_or("#000000");
            ensure!(
                palette_channels_match(color(expected)?, color(&actual)?),
                "Палитра не подтверждена: LED {led}, отправлено {expected}, прочитано {actual}"
            );
        }
        Ok(())
    }
    // The KD87A rejects the next F5 with FF until the previous read is
    // closed with 02, as in the vendor's read path at 0x42c205.
    pub fn led_frame(&self) -> Result<Map<String>> {
        self.cmd(245, 9, 0, false)?;
        let result = self.ack(245).and_then(|_| self.read_led_data());
        // Close the read even when the data was short or failed validation.
        let close = self.cmd(2, 0, 0, true);
        let frame = result?;
        close?;
        Ok(frame)
    }
    fn read_led_data(&self) -> Result<Map<String>> {
        let mut buf = Vec::new();
        for _ in 0..9 {
            thread::sleep(Duration::from_millis(5));
            buf.extend(self.recv()?)
        }
        let mut result = Map::new();
        for k in &layouts()[&self.device.model] {
            let pos = k.led as usize * 4;
            ensure!(buf[pos] == 0 || buf[pos] == k.led, "Неверный индекс RGB");
            result.insert(
                k.led,
                format!(
                    "#{:02x}{:02x}{:02x}",
                    buf[pos + 1],
                    buf[pos + 2],
                    buf[pos + 3]
                ),
            );
        }
        Ok(result)
    }
    pub fn macros(&self, map: &Map<Vec<Tap>>) -> Result<()> {
        self.table(21, &bank(map)?, 25, false)
    }
    pub fn clock(&self, slot: u8) -> Result<()> {
        ensure!(
            self.device.model == "kb" && (1..=2).contains(&slot),
            "Некорректный слот часов"
        );
        self.probe().context("Открытие сеанса часов")?;
        self.cmd(0x28, 1, 0, true)
            .context("Подготовка записи часов")?;
        let now = Local::now();
        let packet = clock_packet(slot, &now);
        self.send(&packet)?;
        // DeviceDriver 1.0.2.1 (0x424c12): the time payload itself requires
        // a GET_FEATURE handshake before the final SAVE command.
        thread::sleep(Duration::from_millis(35));
        let response = self.recv().context("Чтение ответа на пакет времени");
        let close = self
            .cmd(2, 0, 0, true)
            .context("Завершение синхронизации часов");
        // An echo confirms transport only. This firmware exposes no RTC readback.
        let confirmation = response?;
        ensure!(
            confirmation == packet || (confirmation[..3] == packet[..3] && confirmation[3] == 1),
            "Клавиатура не подтвердила пакет времени ({:02X?})",
            &confirmation[..5]
        );
        close
    }
    pub fn screen(&self, slot: u8, data: &[u8], progress: impl Fn(u8)) -> Result<()> {
        ensure!(self.device.model == "kb" && (1..=2).contains(&slot));
        let bulk = open(
            self.device
                .bulk
                .as_ref()
                .context("Интерфейс экрана отсутствует")?,
        )?;
        let n = data.len() / 4096;
        self.probe()?;
        self.cmd(114, n as u16, slot, true)?;
        let mut packet = [0; 4097];
        for (i, b) in data.as_chunks::<4096>().0.iter().enumerate() {
            packet[1..].copy_from_slice(b);
            ensure!(bulk.write(&packet)? == 4097, "Неполная запись");
            ensure!(
                bulk.read_timeout(&mut [0; 64], 500)? > 0,
                "Экран не подтвердил блок {}",
                i + 1
            );
            progress(((i + 1) * 100 / n) as u8)
        }
        self.cmd(2, 0, 0, true)
    }
    pub fn live(&self, frame: &[u8; 512]) -> Result<()> {
        self.cmd(32, 8, 0, false)?;
        for c in frame.as_chunks::<64>().0 {
            self.send(c)?
        }
        self.cmd(2, 0, 0, false)
    }
}
// F5 returns the LED output after firmware channel scaling. Compare the
// on/off pattern; exact RGB bytes are not a mirror of the submitted table.
fn palette_channels_match(request: [u8; 3], observed: [u8; 3]) -> bool {
    request.into_iter().zip(observed).all(|(a, b)| match a {
        0 => b == 0,
        1..=7 => true,
        _ => b > 0,
    })
}
fn clock_packet<T: chrono::TimeZone>(slot: u8, d: &chrono::DateTime<T>) -> [u8; 64] {
    let mut b = [0; 64];
    // Firmware 1.02 checks the page selector and RTC marker separately.
    // Leave the current display page selected when setting the time.
    b[..11].copy_from_slice(&[
        0,
        slot,
        90,
        (d.year() % 2000) as u8,
        d.month() as u8,
        d.day() as u8,
        d.hour() as u8,
        d.minute() as u8,
        d.second() as u8,
        0,
        d.weekday().num_days_from_sunday() as u8,
    ]);
    b[62..].copy_from_slice(&[170, 85]);
    b
}

// Dark Project Driver 1.0.2.1, 0x44d498: the per-key mode uses the
// default_brightness from the device layout, followed by its AA55 trailer.
fn custom_lighting_mode() -> [u8; 64] {
    let mut report = [0; 64];
    report[0] = 0x80;
    report[9] = 5;
    report[14..16].copy_from_slice(&[0xaa, 0x55]);
    report
}

pub fn bank(map: &Map<Vec<Tap>>) -> Result<Vec<u8>> {
    ensure!(
        map.values().map(Vec::len).sum::<usize>() <= 168,
        "Превышен лимит 168 нажатий"
    );
    let mut b = vec![0; 400];
    if let Some(&last) = map.keys().last() {
        ensure!(last < 100);
        for id in 0..=last {
            let off = id as usize * 4;
            let Some(list) = map.get(&id).filter(|v| !v.is_empty()) else {
                b[off..off + 4].fill(255);
                continue;
            };
            let pos = b.len();
            b[off..off + 2].copy_from_slice(&(pos as u16).to_le_bytes());
            b.extend(((list.len() * 4) as u16).to_le_bytes());
            b.extend([0; 6]);
            for t in list {
                for (flag, ms) in [(176, 10), (48, t.ms)] {
                    let [lo, hi] = ms.to_le_bytes();
                    b.extend([0, 0, t.code, flag, lo, hi, 0, 80])
                }
            }
        }
    }
    let n = (b.len().div_ceil(64) + 1) * 64;
    ensure!(
        n <= 3584,
        "Банк макросов переполнен. Удалите часть нажатий или освободите слоты."
    );
    b.resize(n, 0);
    b[n - 2..].copy_from_slice(&[170, 85]);
    Ok(b)
}
pub fn frames(path: &Path) -> Result<Vec<u8>> {
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut data = vec![255; 256];
    data[0] = 0;
    let mut append = |img: image::DynamicImage, ticks: &[u8]| {
        let start = data.len();
        let rgba = img
            .resize(240, 135, image::imageops::FilterType::Triangle)
            .into_rgba8();
        let mut canvas = image::RgbaImage::from_pixel(240, 135, image::Rgba([0, 0, 0, 255]));
        image::imageops::overlay(
            &mut canvas,
            &rgba,
            ((240 - rgba.width()) / 2).into(),
            ((135 - rgba.height()) / 2).into(),
        );
        for p in canvas.pixels() {
            let [r, g, b, _] = p.0;
            let word = ((r as u16 & 248) << 8) | ((g as u16 & 252) << 3) | (b as u16 >> 3);
            data.extend(word.to_le_bytes())
        }
        let end = data.len();
        for (i, &delay) in ticks.iter().enumerate() {
            if i > 0 {
                data.extend_from_within(start..end);
            }
            let count = data[0] as usize + 1;
            data[count] = delay;
            data[0] = count as u8;
        }
    };
    if reader.format() == Some(image::ImageFormat::Gif) {
        let mut input = reader.into_inner();
        let mut options = gif::DecodeOptions::new();
        options.skip_frame_decoding(true);
        let mut gif = options.read_info(&mut input)?;
        let mut ends = Vec::new();
        let mut total = 0u64;
        while let Some(frame) = gif.read_next_frame()? {
            // GIF delays are centiseconds. Give frames without a delay 100 ms.
            total += if frame.delay == 0 {
                50
            } else {
                u64::from(frame.delay) * 5
            };
            ends.push(total);
        }
        ensure!(!ends.is_empty(), "GIF не содержит кадров");
        drop(gif);
        input.rewind()?;
        let schedule = frame_schedule(&ends);
        let mut planned = schedule.iter().peekable();
        for (index, frame) in image::codecs::gif::GifDecoder::new(input)?
            .into_frames()
            .enumerate()
        {
            let frame = frame?;
            let ticks: Vec<_> = std::iter::from_fn(|| planned.next_if(|(id, _)| *id == index))
                .map(|(_, delay)| *delay)
                .collect();
            if !ticks.is_empty() {
                append(frame.into_buffer().into(), &ticks);
            }
        }
        ensure!(
            planned.next().is_none(),
            "Не удалось прочитать все кадры GIF"
        );
    } else {
        append(reader.decode()?, &[50]);
    }
    data.resize(data.len().div_ceil(4096) * 4096, 255);
    Ok(data)
}
// Times are in the display's 2 ms units. Keep exact timings when they fit.
fn frame_schedule(ends: &[u64]) -> Vec<(usize, u8)> {
    let mut exact = Vec::new();
    let mut start = 0;
    for (index, &end) in ends.iter().enumerate() {
        let mut remaining = end - start;
        while remaining > 0 && exact.len() < 69 {
            let ticks = remaining.min(255);
            exact.push((index, ticks as u8));
            remaining -= ticks;
        }
        if remaining > 0 || (exact.len() == 69 && index + 1 < ends.len()) {
            let total = *ends.last().unwrap();
            let playback = total.min(69 * 255);
            return (0..69)
                .map(|i| {
                    let index = ends.partition_point(|&end| end <= i * total / 69);
                    let delay = (i + 1) * playback / 69 - i * playback / 69;
                    (index, delay as u8)
                })
                .collect();
        }
        start = end;
    }
    exact
}
#[cfg(test)]
mod tests {
    #[test]
    fn local_clock_packet_contains_slot_date_time_and_sunday_zero() {
        use chrono::TimeZone;
        let zone = chrono::FixedOffset::east_opt(3 * 3600).unwrap();
        let date = zone.with_ymd_and_hms(2026, 11, 29, 0, 4, 59).unwrap();
        let mut expected = [0u8; 64];
        expected[..11].copy_from_slice(&[0, 2, 0x5a, 26, 11, 29, 0, 4, 59, 0, 0]);
        expected[62..].copy_from_slice(&[0xaa, 0x55]);
        assert_eq!(super::clock_packet(2, &date), expected);
    }
    #[test]
    #[ignore = "sets the connected keyboard clock to local time"]
    fn sync_physical_keyboard_clock() -> anyhow::Result<()> {
        let d = super::devices()?
            .into_iter()
            .find(|d| d.model == "kb")
            .ok_or_else(|| anyhow::anyhow!("KD87A отсутствует"))?;
        super::Session::open(&d)?.clock(1)?;
        println!(
            "{}: подтверждена отправка местного времени {}",
            d.name,
            chrono::Local::now().format("%F %T %:z")
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires a connected KD87A with hidraw access"]
    fn consecutive_live_frames() -> anyhow::Result<()> {
        let d = super::devices()?
            .into_iter()
            .find(|d| d.model == "kb")
            .ok_or_else(|| anyhow::anyhow!("KD87A отсутствует"))?;
        let mut previous = None;
        let mut changes = 0;
        for _ in 0..6 {
            let frame = super::Session::open(&d)?.led_frame()?;
            assert_eq!(frame.len(), crate::profile::layouts()["kb"].len());
            if previous.as_ref().is_some_and(|p| p != &frame) {
                changes += 1
            }
            previous = Some(frame);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        println!("6 полных кадров, изменений между кадрами: {changes}");
        Ok(())
    }

    #[test]
    fn reported_channels_accept_firmware_scaling_and_detect_swapped_leds() {
        assert!(super::palette_channels_match([255, 0, 0], [168, 0, 0]));
        assert!(super::palette_channels_match(
            [178, 154, 255],
            [117, 152, 253]
        ));
        assert!(!super::palette_channels_match([0, 255, 0], [0, 0, 253]));
        assert!(!super::palette_channels_match([255, 255, 255], [0, 0, 0]));
    }
    #[test]
    fn custom_mode_enables_leds_and_contains_vendor_trailer() {
        let mut expected = [0; 64];
        expected[..16].copy_from_slice(&[128, 0, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 170, 85]);
        assert_eq!(super::custom_lighting_mode(), expected);
    }
    use super::*;
    #[test]
    fn macro_capacity_includes_per_slot_headers() {
        let tap = Tap { code: 4, ms: 50 };
        let mut map = Map::new();
        map.insert(0, vec![tap.clone(); 168]);
        assert!(bank(&map).is_ok());
        map.insert(0, vec![tap.clone(); 70]);
        for id in 1..100 {
            map.insert(id, vec![tap.clone()]);
        }
        map.get_mut(&0).unwrap().pop();
        assert!(bank(&map).is_err());
        map.insert(0, vec![tap; 46]);
        assert_eq!(bank(&map).unwrap().len(), 3584);
    }
    #[test]
    fn macro_offsets_include_sparse_slots_and_delays() {
        let mut m = Map::new();
        m.insert(2, vec![Tap { code: 4, ms: 257 }]);
        let b = bank(&m).unwrap();
        assert_eq!(&b[..8], &[255; 8]);
        assert_eq!(&b[8..12], &[144, 1, 0, 0]);
        assert_eq!(&b[400..402], &[4, 0]);
        assert_eq!(
            &b[408..424],
            &[0, 0, 4, 176, 10, 0, 0, 80, 0, 0, 4, 48, 1, 1, 0, 80]
        );
        assert_eq!(b.len(), 512);
        assert_eq!(&b[510..], &[170, 85])
    }
    #[test]
    fn long_gif_samples_entire_animation_and_fits_with_black_bars() {
        let path = std::env::temp_dir().join(format!("kd87-animation-{}.gif", std::process::id()));
        {
            let mut encoder = gif::Encoder::new(
                fs::File::create(&path).unwrap(),
                1,
                1,
                &[255, 0, 0, 0, 0, 255],
            )
            .unwrap();
            for i in 0..100 {
                let frame = gif::Frame {
                    width: 1,
                    height: 1,
                    delay: 5,
                    buffer: vec![u8::from(i >= 80)].into(),
                    ..Default::default()
                };
                encoder.write_frame(&frame).unwrap();
            }
        }
        let data = frames(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(data[0], 69);
        assert_eq!(
            data[1..70].iter().map(|&v| u32::from(v) * 2).sum::<u32>(),
            5000
        );
        let center = 256 + (67 * 240 + 120) * 2;
        let last = center + 68 * 240 * 135 * 2;
        assert_eq!(&data[256..258], &[0, 0]);
        assert_eq!(&data[center..center + 2], &[0, 248]);
        assert_eq!(&data[last..last + 2], &[31, 0]);
    }
    #[test]
    fn screen_uses_rgb565_and_padded_chunks() {
        let path = std::env::temp_dir().join(format!("kd87-screen-{}.png", std::process::id()));
        let img = image::RgbImage::from_pixel(240, 135, image::Rgb([255u8, 0, 0]));
        img.save(&path).unwrap();
        let b = frames(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(b[0], 1);
        assert_eq!(&b[256..260], &[0, 248, 0, 248]);
        assert_eq!(b.len(), 16 * 4096);
        assert_eq!(b[b.len() - 1], 255)
    }
}
