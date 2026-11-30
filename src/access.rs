use std::{
    error::Error,
    fmt,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct AccessDenied(pub PathBuf);
impl fmt::Display for AccessDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Linux закрыл доступ к {}", self.0.display())
    }
}
impl Error for AccessDenied {}

const NAME: &str = "70-kd87a-studio.rules";
const RULE: &str = include_str!("../70-kd87a-studio.rules");

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\"'\"'"))
}

fn install_command(dir: Option<&Path>) -> String {
    let destination = format!("/etc/udev/rules.d/{NAME}");
    let rule = dir.map(|d| d.join(NAME));
    match rule
        .as_deref()
        .filter(|p| std::fs::read(p).ok().as_deref() == Some(RULE.as_bytes()))
        .and_then(Path::to_str)
    {
        Some(p) => format!("sudo install -m 0644 -- {} {destination}", quote(p)),
        None => format!(
            "printf '%s' {} | sudo tee {destination} >/dev/null",
            quote(RULE)
        ),
    }
}
pub fn installed() -> bool {
    [
        "/etc/udev/rules.d",
        "/run/udev/rules.d",
        "/usr/lib/udev/rules.d",
    ]
    .iter()
    .find_map(|dir| std::fs::read(Path::new(dir).join(NAME)).ok())
    .as_deref()
        == Some(RULE.as_bytes())
}
impl AccessDenied {
    pub fn command(&self) -> String {
        let exe = std::env::current_exe().ok();
        let mut steps = Vec::new();
        if !installed() {
            steps.push(install_command(exe.as_deref().and_then(Path::parent)))
        }
        steps.push(String::from("sudo udevadm control --reload-rules"));
        if let Some(device) = crate::usb::devices()
            .unwrap_or_default()
            .into_iter()
            .find(|d| d.ctrl == self.0 || d.bulk.as_ref() == Some(&self.0))
        {
            let nodes: Vec<_> = std::iter::once(device.ctrl)
                .chain(device.bulk)
                .filter_map(|p| {
                    std::fs::canonicalize(Path::new("/sys/class/hidraw").join(p.file_name()?)).ok()
                })
                .map(|p| quote(&p.to_string_lossy()))
                .collect();
            if !nodes.is_empty() {
                steps.push(format!(
                    "sudo udevadm trigger --action=add --settle {}",
                    nodes.join(" ")
                ))
            }
        }
        steps.join(" && ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_rule_handles_spaces_and_quotes() {
        let dir = std::env::temp_dir().join(format!("kd87a 'menu' {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(NAME), RULE).unwrap();
        let cmd = install_command(Some(&dir));
        assert!(cmd.starts_with("sudo install"));
        assert!(cmd.contains("'\"'\"'menu'\"'\"'"));
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn standalone_binary_offers_embedded_rule() {
        let cmd = install_command(None);
        assert!(cmd.contains("sudo tee /etc/udev/rules.d/70-kd87a-studio.rules"));
        assert!(cmd.contains("DP-KD-87A-000101-GMS"));
    }
}
