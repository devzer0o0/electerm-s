//! The built-in table is a data-only conversion of the two app defaults and
//! @electerm/electerm-themes 2.0.0. See LICENSE.electerm-themes.
use super::*;
use rune::Color;
use std::{cell::Cell, collections::BTreeSet, sync::LazyLock};

const DATA: &str = include_str!("themes.tsv");
pub(super) static SLOTS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| DATA.lines().next().unwrap().split('\t').skip(3).collect());
pub(super) static BUILTIN: LazyLock<Vec<Theme>> = LazyLock::new(|| {
    DATA.lines()
        .skip(1)
        .map(|row| {
            let mut fields = row.split('\t');
            Theme {
                id: fields.next().unwrap().into(),
                name: fields.next().unwrap().into(),
                tags: fields
                    .next()
                    .unwrap()
                    .split(',')
                    .map(String::from)
                    .collect(),
                colors: fields.map(String::from).collect(),
            }
        })
        .collect()
});

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Collection {
    pub custom: Vec<Theme>,
    pub favorites: BTreeSet<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub tags: Vec<String>,
    pub colors: Vec<String>,
}

impl Config {
    pub(super) fn themes(&self) -> impl Iterator<Item = &Theme> {
        BUILTIN.iter().chain(self.palettes.custom.iter())
    }
    pub(super) fn active(&self) -> &Theme {
        self.themes()
            .find(|t| t.id == self.theme)
            .unwrap_or(&BUILTIN[0])
    }
}

pub(super) fn theme_choices(config: &Config) -> Vec<(String, String)> {
    config
        .themes()
        .map(|t| (t.id.clone(), t.name.clone()))
        .collect()
}
pub(super) fn light_theme(config: &Config) -> bool {
    config.active().light()
}

pub(super) fn color(value: &str) -> Option<(u32, f32)> {
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            3 => Some((((n & 0xf00) << 8 | (n & 0xf0) << 4 | (n & 0xf)) * 17, 1.)),
            6 => Some((n, 1.)),
            8 => Some((n >> 8, (n & 255) as f32 / 255.)),
            _ => None,
        };
    }
    let (rgba, body) = if let Some(s) = value.strip_prefix("rgba(") {
        (true, s)
    } else {
        (false, value.strip_prefix("rgb(")?)
    };
    let mut items = body.strip_suffix(')')?.split(',').map(str::trim);
    let r: u8 = items.next()?.parse().ok()?;
    let g: u8 = items.next()?.parse().ok()?;
    let b: u8 = items.next()?.parse().ok()?;
    let alpha = if rgba {
        items.next()?.parse().ok()?
    } else {
        1.
    };
    if items.next().is_some() || !(0.0..=1.0).contains(&alpha) {
        return None;
    }
    Some((u32::from_be_bytes([0, r, g, b]), alpha))
}

fn is_light(rgb: u32) -> bool {
    let [_, r, g, b] = rgb.to_be_bytes();
    r as u32 * 299 + g as u32 * 587 + b as u32 * 114 > 127500
}
impl Theme {
    pub fn blank() -> Self {
        Self {
            id: String::new(),
            name: "新主题".into(),
            ..BUILTIN[0].clone()
        }
    }
    pub fn builtin(&self) -> bool {
        self.id.starts_with("iterm#") || matches!(&*self.id, "default" | "defaultLight")
    }
    pub fn online(&self) -> bool {
        self.id.starts_with("online#")
    }
    pub fn caption(&self) -> &str {
        if self.id == "default" {
            "默认"
        } else {
            &self.name
        }
    }
    pub fn raw(&self, i: usize) -> &str {
        self.colors
            .get(i)
            .map(String::as_str)
            .unwrap_or_else(|| &BUILTIN[0].colors[i])
    }
    pub fn rgb(&self, i: usize) -> u32 {
        color(self.raw(i)).unwrap_or_default().0
    }
    pub fn hue(&self, i: usize) -> Color {
        let (rgb, alpha) = color(self.raw(i)).unwrap_or_default();
        Color::srgb(rgb).alpha(alpha)
    }
    pub fn light(&self) -> bool {
        is_light(self.rgb(11))
    }
    pub fn text(&self) -> String {
        SLOTS
            .iter()
            .enumerate()
            .map(|(i, k)| format!("{k}={}", self.raw(i)))
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn set(&mut self, slot: usize, value: &str) -> Result<(), String> {
        if slot >= self.colors.len()
            || value.len() > 64
            || color(value).is_none_or(|(_, a)| slot < 12 && a != 1.)
        {
            return Err("无效颜色，请使用 #RGB 或 #RRGGBB".into());
        }
        self.colors[slot] = value.into();
        Ok(())
    }
    pub fn parse(&self, text: &str) -> Result<Self, String> {
        if text.len() > 2048 {
            return Err("主题内容过长".into());
        }
        let mut result = self.clone();
        let mut seen = BTreeSet::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (name, value) = line.split_once('=').ok_or("主题格式应为 属性=颜色")?;
            let value = value.trim();
            let name = match name.trim() {
                "themeName" => {
                    result.name = value.chars().take(50).collect();
                    continue;
                }
                "terminal:selection" => "terminal:selectionBackground",
                n => n,
            };
            let slot = SLOTS
                .iter()
                .position(|&k| k == name)
                .ok_or_else(|| format!("未知颜色 · {name}"))?;
            result
                .set(slot, value)
                .map_err(|err| format!("{name} · {err}"))?;
            seen.insert(name);
        }
        if let Some(field) = SLOTS.iter().find(|&&k| !seen.contains(k)) {
            return Err(format!("缺少颜色 · {field}"));
        }
        Ok(result)
    }
}

// Rune builds a window on one thread. Establish the selected palette before
// constructing any children. The preview never changes persisted preferences.
thread_local! {
    static CURRENT: Cell<Option<[u32;33]>>=const {Cell::new(None)};
    static PREVIEW: Cell<Option<[u32;33]>>=const {Cell::new(None)};
}
fn colors(t: &Theme) -> [u32; 33] {
    std::array::from_fn(|i| t.rgb(i))
}

pub(super) fn preview(t: Option<&Theme>) {
    PREVIEW.set(t.map(colors));
}
pub fn set_palette(cfg: &Config) {
    CURRENT.set(
        PREVIEW
            .get()
            .or_else(|| (cfg.theme != "default").then(|| colors(cfg.active()))),
    );
    super::locales::set(&cfg.language);
}
pub fn themed(rgb: u32) -> u32 {
    let Some(p) = CURRENT.get() else {
        return rgb;
    };
    match rgb {
        BG => p[11],
        FG | 0xbbbbbb => p[2],
        EDGE => p[1],
        MUTED => p[4],
        0x777777 => p[5],
        PRIMARY | 0x0677ad => p[6],
        0x06d6a0 => p[8],
        0xef476f => p[9],
        0xe55934 => p[10],
        FIELD | 0x2d2d37 | 0x393940 | 0x111116 if is_light(p[11]) => p[1],
        LINE | 0x40404c if is_light(p[11]) => p[5],
        _ => rgb,
    }
}
pub fn terminal_color(key: &str, fallback: u32) -> u32 {
    let Some(p) = CURRENT.get() else {
        return fallback;
    };
    if key == "background" {
        return p[11];
    }
    SLOTS
        .iter()
        .position(|k| k.strip_prefix("terminal:") == Some(key))
        .map_or(fallback, |i| p[i])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_builtins_round_trip() {
        assert_eq!(SLOTS.len(), 33);
        assert_eq!(BUILTIN.len(), 313);
        let mut ids = BTreeSet::new();
        for theme in BUILTIN.iter() {
            assert!(ids.insert(theme.id.clone()));
            assert_eq!(theme.colors.len(), 33);
            assert!(theme.parse(&theme.text()).unwrap() == *theme);
        }
    }
    #[test]
    fn valid_colors_only() {
        assert!(is_light(0x66ffff));
        assert!(!is_light(0xde0022));
        assert_eq!(color("#08c"), Some((PRIMARY, 1.)));
        assert_eq!(color("rgba(200, 200, 200, 0.6)"), Some((0xc8c8c8, 0.6)));
        for value in [
            "#00",
            "#fffff",
            "#aaa;display:none",
            "rgba(1,2,3,2)",
            "rgba(1,2,3,NaN)",
            "",
        ] {
            assert!(color(value).is_none());
        }
        let t = Theme::blank();
        assert!(
            t.parse(&t.text().replace("primary=#08c", "primary=#12345680"))
                .is_err()
        );
        assert!(t.parse("main=#123456").is_err());
    }
    #[test]
    fn selected_theme_reaches_both_renderers() {
        let cfg = Config {
            theme: "iterm#3024 Day".into(),
            ..Config::default()
        };
        set_palette(&cfg);
        assert_eq!(themed(BG), 0xf7f7f7);
        assert_eq!(terminal_color("red", 0), 0xdb2d20);
        set_palette(&Config::default());
        assert_eq!(themed(BG), BG);
    }
}
