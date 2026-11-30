use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
pub type Map<T> = BTreeMap<u8, T>;
#[derive(Deserialize, Clone, Debug)]
pub struct Key {
    pub label: String,
    pub slot: u8,
    pub led: u8,
    pub code: u8,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(rename = "fn")]
    pub locked: bool,
}
pub fn layouts() -> BTreeMap<String, Vec<Key>> {
    serde_json::from_str(include_str!("../layouts.json")).expect("layout")
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Rgb {
    pub effect: u8,
    pub color: String,
    pub brightness: u8,
    pub speed: u8,
    pub direction: u8,
    pub rainbow: bool,
}
impl Default for Rgb {
    fn default() -> Self {
        Self {
            effect: 1,
            color: "#b29aff".into(),
            brightness: 5,
            speed: 3,
            direction: 0,
            rainbow: false,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Tap {
    pub code: u8,
    pub ms: u16,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    pub base: Map<[u8; 4]>,
    #[serde(rename = "fn")]
    pub function: Map<[u8; 4]>,
    pub colors: Map<String>,
    pub macros: Map<Vec<Tap>>,
    pub rgb: Rgb,
}
#[derive(Serialize, Deserialize)]
pub struct Document {
    pub version: u8,
    pub model: String,
    pub profile: Profile,
}
pub fn color(s: &str) -> Result<[u8; 3]> {
    ensure!(
        s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit()),
        "Некорректный цвет"
    );
    Ok([
        u8::from_str_radix(&s[1..3], 16)?,
        u8::from_str_radix(&s[3..5], 16)?,
        u8::from_str_radix(&s[5..7], 16)?,
    ])
}
pub fn read(path: &Path, model: &str) -> Result<Profile> {
    let doc: Document = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(
        doc.version == 1 && doc.model == model,
        "Профиль создан для другого устройства или версии"
    );
    let p = doc.profile;
    let all = layouts();
    let keys = &all[model];
    let valid_code = |c: u8| {
        all.values()
            .flatten()
            .any(|k| k.code == c && k.label != "Fn")
    };
    for (slot, a) in p.base.iter().chain(&p.function) {
        ensure!(
            keys.iter().any(|k| k.slot == *slot && k.label != "Fn"),
            "Неизвестная клавиша"
        );
        ensure!(
            matches!(
                a,
                [0, 0, 0, 0] | [5, 3, 0, 0] | [3, 226 | 233 | 234 | 205, 0, 0] | [6, 0..=99, 0, 0]
            ) || (a[0] == 2 && a[3] == 0 && (a[2] == 0 || valid_code(a[2]))),
            "Неизвестное назначение"
        )
    }
    for (id, c) in &p.colors {
        ensure!(keys.iter().any(|k| k.led == *id), "Неизвестный светодиод");
        color(c)?;
    }
    ensure!(
        p.macros.values().map(Vec::len).sum::<usize>() <= 168
            && p.macros
                .iter()
                .all(|(n, v)| *n < 100 && v.iter().all(|t| valid_code(t.code) && t.ms >= 10)),
        "Некорректный банк макросов"
    );
    let r = &p.rgb;
    color(&r.color)?;
    ensure!(
        r.effect < 20 && r.direction < 4 && r.brightness <= 5 && r.speed <= 5,
        "Некорректный эффект"
    );
    Ok(p)
}
pub fn path(model: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    dir.join("kd87a-native").join(format!("{model}.json"))
}
pub fn save(path: &Path, model: &str, p: &Profile) -> Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let data = serde_json::to_vec_pretty(&Document {
        version: 1,
        model: model.into(),
        profile: p.clone(),
    })?;
    fs::write(&temp, data)?;
    fs::rename(temp, path)?;
    Ok(())
}
pub const EFFECTS: [&str; 20] = [
    "Выключена",
    "Постоянный свет",
    "При нажатии",
    "Гаснет при нажатии",
    "Искры",
    "Падение",
    "Перелив",
    "Дыхание",
    "Спектр",
    "От центра",
    "Прокрутка",
    "Волна",
    "Вращение",
    "Вспышка",
    "Луч",
    "Рябь",
    "Поток",
    "Пульсация",
    "Наклон",
    "Челнок",
];
