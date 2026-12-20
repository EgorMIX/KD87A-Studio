use anyhow::{ensure, Context, Result};
use gtk::{gio, glib, prelude::*};
use semver::Version;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::Path,
    process::{Command, Stdio},
};

const RELEASES: &str = "https://github.com/EgorMIX/KD87A-Studio/releases";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const ARCH: &str = std::env::consts::ARCH;

fn curl(url: &str) -> Command {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-q",
        "-fsSL",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "6",
        "--max-time",
        "60",
        "--max-filesize",
        "33554432",
        url,
    ]);
    cmd
}

fn newer(url: &str, current: &str) -> Result<Option<Version>> {
    let tag = url
        .strip_prefix(&format!("{RELEASES}/tag/v"))
        .context("Неизвестный адрес выпуска")?;
    let version = Version::parse(tag)?;
    Ok(
        (version.pre.is_empty() && version.cmp_precedence(&Version::parse(current)?).is_gt())
            .then_some(version),
    )
}

fn check() -> Result<Option<Version>> {
    let output = curl(&format!("{RELEASES}/latest"))
        .args([
            "--head",
            "--max-time",
            "15",
            "-o",
            "/dev/null",
            "-w",
            "%{url_effective}",
        ])
        .output()
        .context("Для проверки обновлений нужен curl")?;
    ensure!(
        output.status.success(),
        "GitHub недоступен. Проверьте подключение и повторите попытку."
    );
    newer(std::str::from_utf8(&output.stdout)?, CURRENT)
}

fn verify(archive: &[u8], manifest: &str, name: &str) -> Result<()> {
    let digest = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, archive)
        .context("Ошибка расчёта SHA-256")?;
    let entry = format!("{digest}  {name}");
    ensure!(
        manifest.lines().any(|line| line == entry),
        "Контрольная сумма архива не совпадает"
    );
    Ok(())
}

fn install(version: &Version, exe: &Path) -> Result<()> {
    let original = fs::metadata(exe)?;
    let dir = exe
        .parent()
        .context("Нет каталога программы")?
        .join(format!(".kd87a-update-{}", glib::uuid_string_random()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .context("Нет доступа к каталогу программы")?;
    let result = (|| -> Result<()> {
        let base = format!("{RELEASES}/download/v{version}");
        let bundle = format!("KD87A-Studio-linux-{ARCH}");
        let name = format!("{bundle}.tar.gz");
        let archive = dir.join(&name);
        let sums = curl(&format!("{base}/SHA256SUMS-{ARCH}.txt")).output()?;
        ensure!(
            sums.status.success(),
            "Не удалось получить контрольные суммы"
        );
        let status = curl(&format!("{base}/{name}"))
            .arg("-o")
            .arg(&archive)
            .status()?;
        ensure!(status.success(), "Не удалось скачать архив для {ARCH}");
        verify(
            &fs::read(&archive)?,
            std::str::from_utf8(&sums.stdout)?,
            &name,
        )?;
        let staged = dir.join("kd87a-studio");
        let status = Command::new("tar")
            .env_remove("TAR_OPTIONS")
            .arg("-xOzf")
            .arg(&archive)
            .arg(format!("{bundle}/kd87a-studio"))
            .stdout(Stdio::from(fs::File::create(&staged)?))
            .status()?;
        ensure!(
            status.success() && fs::metadata(&staged)?.len() > 0,
            "Ошибка распаковки архива"
        );
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
        let probe = Command::new(&staged).arg("--version").output()?;
        ensure!(
            probe.status.success()
                && String::from_utf8_lossy(&probe.stdout).trim()
                    == format!("KD87A Studio {version}"),
            "Версия несовместима с системой или не совпадает с выпуском"
        );
        ensure!(
            fs::metadata(exe)?.ino() == original.ino(),
            "Программа уже изменилась. Перезапустите её."
        );
        fs::rename(staged, exe)?;
        Ok(())
    })();
    let _ = fs::remove_dir_all(dir);
    result
}

fn portable(exe: &Path) -> bool {
    exe.starts_with(glib::home_dir())
        && exe.file_name().is_some_and(|n| n == "kd87a-studio")
        && !exe.starts_with(glib::home_dir().join(".cargo/bin"))
        && !exe.components().any(|c| c.as_os_str() == "target")
}

pub fn setup(window: &gtk::ApplicationWindow, button: &gtk::Button) {
    let weak = window.downgrade();
    button.connect_clicked(move |b| {
        if let Some(window) = weak.upgrade() {
            start(&window, b, true);
        }
    });
    start(window, button, false);
}

fn start(window: &gtk::ApplicationWindow, button: &gtk::Button, manual: bool) {
    button.set_sensitive(false);
    button.set_label("Проверка…");
    let window = window.clone();
    let button = button.clone();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(check)
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Ошибка проверки")));
        button.set_label("Обновления");
        button.set_sensitive(true);
        if !window.is_visible() {
            return;
        }
        let version = match result {
            Ok(Some(v)) => v,
            other => {
                if manual {
                    let msg = match other {
                        Err(e) => e.to_string(),
                        _ => format!("Установлена актуальная версия {CURRENT}"),
                    };
                    gtk::AlertDialog::builder()
                        .message(msg)
                        .build()
                        .show(Some(&window));
                }
                return;
            }
        };
        let exe = std::env::current_exe().ok().filter(|path| portable(path));
        let (action, detail) = if exe.is_some() {
            ("Обновить", "Скачать с GitHub, проверить SHA-256 и заменить программу. Изменения вступят в силу при следующем запуске.")
        } else {
            (
                "Открыть выпуск",
                "Скачайте пакет для своей системы и установите его через менеджер пакетов.",
            )
        };
        let dialog = gtk::AlertDialog::builder()
            .message(format!("Доступна KD87A Studio {version}"))
            .detail(format!("Сейчас установлена версия {CURRENT}. {detail}"))
            .buttons(["Позже", action])
            .cancel_button(0)
            .default_button(0)
            .build();
        if !matches!(dialog.choose_future(Some(&window)).await, Ok(1)) {
            return;
        }
        let url = format!("{RELEASES}/tag/v{version}");
        let Some(exe) = exe else {
            gtk::UriLauncher::new(&url).launch(Some(&window), gio::Cancellable::NONE, |_| {});
            return;
        };
        button.set_sensitive(false);
        button.set_label("Загрузка…");
        let _hold = window.application().map(|app| app.hold());
        let result = gio::spawn_blocking(move || install(&version, &exe)).await;
        if !window.is_visible() {
            return;
        }
        let msg = match result {
            Ok(Ok(())) => {
                button.set_label("Перезапустите Studio");
                "Обновление установлено. Закройте и снова запустите KD87A Studio.".to_owned()
            }
            error => {
                button.set_sensitive(true);
                button.set_label("Обновления");
                let reason = match error {
                    Ok(Err(e)) => e.to_string(),
                    _ => "Ошибка установки".into(),
                };
                format!("{reason}. Скачайте выпуск вручную с {url}")
            }
        };
        gtk::AlertDialog::builder()
            .message(msg)
            .build()
            .show(Some(&window));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_new_stable_versions_from_this_repo() {
        for tag in ["0.1.1", "0.1.2", "0.2.0-beta.1"] {
            assert!(newer(&format!("{RELEASES}/tag/v{tag}"), "0.1.2")
                .unwrap()
                .is_none());
        }
        assert!(newer(&format!("{RELEASES}/tag/v0.1.10"), "0.1.2")
            .unwrap()
            .is_some());
        assert!(newer("https://example.org/tag/v1.0.0", "0.1.2").is_err());
    }
    #[test]
    #[ignore = "downloads the published release and updates a temporary copy"]
    fn install_published_release() -> Result<()> {
        let version = Version::parse(CURRENT)?;
        let folder = std::env::temp_dir().join(format!("kd87-test-{}", glib::uuid_string_random()));
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
        let exe = folder.join("kd87a-studio");
        fs::write(&exe, b"old version")?;
        let result = install(&version, &exe);
        let installed = fs::metadata(&exe)?.len();
        fs::remove_dir_all(&folder)?;
        result?;
        assert!(installed > 1024);
        assert!(check()?.is_none());
        Ok(())
    }

    #[test]
    fn checksum_must_match_file_and_contents() {
        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  test.tar.gz";
        assert!(verify(b"abc", sums, "test.tar.gz").is_ok());
        assert!(verify(b"abd", sums, "test.tar.gz").is_err());
        assert!(verify(b"abc", sums, "other.tar.gz").is_err());
    }
}
