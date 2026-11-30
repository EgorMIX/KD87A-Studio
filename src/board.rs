use crate::profile::Key;
use crate::profile::Map;
use gtk::{
    cairo::{Context, FontSlant, FontWeight, LinearGradient},
    prelude::*,
    DrawingArea, GestureClick,
};
use std::{cell::RefCell, rc::Rc};
#[derive(Default)]
pub struct Surface {
    pub keys: Vec<Key>,
    pub selected: u8,
    pub pad: bool,
    pub colors: Map<String>,
    pub illuminated: bool,
    pub mapped: Vec<u8>,
}
fn ink(c: &Context, s: &str) {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
    c.set_source_rgb(
        ((v >> 16) & 255) as f64 / 255.,
        ((v >> 8) & 255) as f64 / 255.,
        (v & 255) as f64 / 255.,
    )
}
fn rect(c: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.).min(h / 2.);
    c.new_sub_path();
    for (cx, cy, a) in [
        (x + w - r, y + r, -90_f64),
        (x + w - r, y + h - r, 0.),
        (x + r, y + h - r, 90.),
        (x + r, y + r, 180.),
    ] {
        c.arc(cx, cy, r, a.to_radians(), (a + 90_f64).to_radians())
    }
    c.close_path()
}
fn boxfill(c: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, color: &str) {
    ink(c, color);
    rect(c, x, y, w, h, r);
    let _ = c.fill();
}
fn center(c: &Context, x: f64, y: f64, label: &str, size: f64) {
    c.select_font_face("DejaVu Sans", FontSlant::Normal, FontWeight::Normal);
    c.set_font_size(size);
    if let Ok(ext) = c.text_extents(label) {
        c.move_to(
            x - ext.width() / 2. - ext.x_bearing(),
            y - ext.height() / 2. - ext.y_bearing(),
        );
        let _ = c.show_text(label);
    }
}
pub fn legend(s: &str) -> &str {
    match s {
        "Ctrl_L" | "Ctrl_R" => "Ctrl",
        "Shift_L" | "Shift_R" => "Shift",
        "Alt_L" | "Alt_R" => "Alt",
        "Win_L" => "Super",
        "Backspace" => "⌫",
        "print" => "Prt",
        "CapsLock" => "Caps",
        "insert" => "Ins",
        "Delete" => "Del",
        "Space" => "Space",
        "home" => "Home",
        "end" => "End",
        "APP" => "Menu",
        "//" => "/",
        "~`" => "`",
        "!1" => "1",
        "@2" => "2",
        "#3" => "3",
        "$4" => "4",
        "%5" => "5",
        "^6" => "6",
        "&7" => "7",
        "*8" => "8",
        "(9" => "9",
        ")0" => "0",
        "_‑" | "_-" => "-",
        "+=" => "=",
        "{[" => "[",
        "}}" => "]",
        "|\\" => "\\",
        ":;" => ";",
        "\"'" => "'",
        " ,<" | ",<" => ",",
        ".>" => ".",
        "/?" => "/",
        x => x,
    }
}
fn geometry(s: &Surface, w: f64, h: f64) -> (f64, f64, f64) {
    let max_x = s.keys.iter().map(|k| k.x + k.w).fold(0., f64::max);
    let min_x = s.keys.iter().map(|k| k.x).fold(f64::MAX, f64::min);
    let min_y = s.keys.iter().map(|k| k.y).fold(f64::MAX, f64::min);
    let max_y = s.keys.iter().map(|k| k.y + k.h).fold(0., f64::max);
    let gw = max_x - min_x + 36.;
    let gh = max_y - min_y + 36.;
    let scale = ((w - 54.) / gw).min((h - 38.) / gh).max(0.1);
    (
        scale,
        (w - gw * scale) / 2. + (18. - min_x) * scale,
        (h - gh * scale) / 2. + (18. - min_y) * scale,
    )
}
pub fn widget(surface: Rc<RefCell<Surface>>, select: impl Fn(u8) + 'static) -> DrawingArea {
    let a = DrawingArea::new();
    a.set_content_height(294);
    a.set_hexpand(true);
    a.set_cursor_from_name(Some("pointer"));
    a.set_tooltip_text(Some("Нажмите клавишу, чтобы выбрать её"));
    let model = surface.clone();
    a.set_draw_func(move |_, c, w, h| {
        let s = model.borrow();
        if s.keys.is_empty() {
            return;
        }
        let (w, h) = (w as f64, h as f64);
        let bg = LinearGradient::new(0., 0., w, h);
        bg.add_color_stop_rgb(0., 0.14, 0.145, 0.195);
        bg.add_color_stop_rgb(1., 0.085, 0.09, 0.12);
        let _ = c.set_source(&bg);
        rect(c, 0., 0., w, h, 16.);
        let _ = c.fill();
        for x in (12..w as usize).step_by(15) {
            for y in (12..h as usize).step_by(15) {
                c.set_source_rgba(0.74, 0.72, 0.82, 0.13);
                c.rectangle(x as f64, y as f64, 1.1, 1.1);
                let _ = c.fill();
            }
        }
        let (scale, dx, dy) = geometry(&s, w, h);
        let _ = c.save();
        c.translate(dx, dy);
        c.scale(scale, scale);
        let left = s.keys.iter().map(|k| k.x).fold(f64::MAX, f64::min) - 14.;
        let top = s.keys.iter().map(|k| k.y).fold(f64::MAX, f64::min) - 14.;
        let width = s.keys.iter().map(|k| k.x + k.w).fold(0., f64::max) - left + 14.;
        let height = s.keys.iter().map(|k| k.y + k.h).fold(0., f64::max) - top + 14.;
        boxfill(c, left, top + 5., width, height, 11., "#101017");
        boxfill(c, left, top, width, height, 11., "#393946");
        boxfill(
            c,
            left + 2.,
            top + 2.,
            width - 4.,
            height - 4.,
            10.,
            "#2b2b37",
        );
        if !s.pad {
            boxfill(c, 663., 40., 33., 25., 3., "#151d23");
            ink(c, "#98e0bb");
            center(c, 679.5, 52.5, "DP", 11.);
            for (r, color) in [(12., "#181821"), (10., "#5d5c69"), (8., "#454452")] {
                ink(c, color);
                c.arc(712., 53., r, 0., std::f64::consts::TAU);
                let _ = c.fill();
            }
            ink(c, "#b8b2c9");
            c.move_to(712., 46.);
            c.line_to(712., 50.);
            let _ = c.stroke();
        }
        for k in &s.keys {
            let active = s.selected == k.slot;
            let dark = k.code >= 58 || k.w > 38.;
            let face = if active {
                "#b6a0f5"
            } else if dark {
                "#4a495b"
            } else {
                "#59586c"
            };
            boxfill(c, k.x - 1., k.y + 1., k.w + 2., k.h + 2., 4., "#191923");
            boxfill(c, k.x, k.y, k.w, k.h, 4., face);
            let mut light_text = !active;
            if s.illuminated {
                let [r, g, b] = s
                    .colors
                    .get(&k.led)
                    .and_then(|c| crate::profile::color(c).ok())
                    .unwrap_or([0; 3])
                    .map(|v| (22. + f64::from(v) * 0.83) / 255.);
                c.set_source_rgb(r, g, b);
                rect(c, k.x, k.y, k.w, k.h, 4.);
                let _ = c.fill();
                light_text = 0.2126 * r + 0.7152 * g + 0.0722 * b < 0.57;
                if active {
                    ink(c, "#d7c6ff");
                    rect(c, k.x - 1., k.y - 1., k.w + 2., k.h + 2., 4.);
                    c.set_line_width(1.7);
                    let _ = c.stroke();
                }
            }
            if s.mapped.contains(&k.slot) {
                boxfill(c, k.x + k.w - 6., k.y + 3., 3., 3., 1.5, "#b5ffd2")
            }
            ink(c, if light_text { "#f1eff6" } else { "#201927" });
            let text = legend(&k.label);
            center(
                c,
                k.x + k.w / 2.,
                k.y + k.h / 2.,
                text,
                if text.len() > 3 { 8.5 } else { 10. },
            );
        }
        let _ = c.restore();
    });
    let g = GestureClick::new();
    g.connect_pressed(move |gesture, _, x, y| {
        let Some(area) = gesture.widget() else { return };
        let s = surface.borrow();
        if s.keys.is_empty() {
            return;
        }
        let (scale, dx, dy) = geometry(&s, area.width() as f64, area.height() as f64);
        let (x, y) = ((x - dx) / scale, (y - dy) / scale);
        let slot = s
            .keys
            .iter()
            .find(|k| x >= k.x && x <= k.x + k.w && y >= k.y && y <= k.y + k.h)
            .map(|k| k.slot);
        drop(s);
        if let Some(id) = slot {
            select(id)
        }
    });
    a.add_controller(g);
    a
}
