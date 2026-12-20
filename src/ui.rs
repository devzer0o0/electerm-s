use rune::{Color, Cursor, El, Icon, Pixels, TextStyle, el, row, text};
use std::{collections::HashMap, sync::LazyLock};

pub const BG: u32 = 0x121214;
pub const FG: u32 = 0xdddddd;
pub const MUTED: u32 = 0x888888;
pub const PRIMARY: u32 = 0x0088cc;
pub const FIELD: u32 = 0x23232b;
pub const LINE: u32 = 0x4c4c5c;

pub fn c(rgb: u32) -> Color {
    Color::srgb(crate::preferences::themed(rgb))
}
pub fn label(value: impl Into<String>, size: f32, weight: f32, color: u32) -> El {
    text(value.into())
        .font(TextStyle::new(size, weight))
        .color(c(color))
}
pub fn control(key: impl Into<String>, name: impl Into<String>) -> El {
    row()
        .key(key.into())
        .label(name.into())
        .role("button")
        .cursor(Cursor::Pointer)
        .center()
}

static ICONS: LazyLock<HashMap<&'static str, Icon>> = LazyLock::new(|| {
    include_str!("../assets/icons.tsv")
        .lines()
        .map(|line| {
            let mut fields = line.splitn(3, '\t');
            let name = fields.next().unwrap();
            let view = fields.next().unwrap().parse().unwrap();
            let body = fields.next().unwrap();
            (name, Icon { name, view, body })
        })
        .collect()
});

pub fn icon(name: &str, size: f32, color: u32) -> El {
    let glyph = ICONS.get(name).unwrap_or(&ICONS["question-circle"]);
    rune::icon(glyph, size).color(c(color))
}
pub fn switch(on: bool) -> El {
    row()
        .size(28., 16.)
        .radius(8.)
        .fill(c(if on { PRIMARY } else { 0x454545 }))
        .center_y()
        .pl(if on { 15. } else { 2. })
        .child(el().size(12., 12.).radius(6.).fill(Color::WHITE))
}
fn image(bytes: &[u8]) -> Pixels {
    let (w, h, rgba) = rune::image::png_rgba_bytes(bytes).expect("packaged Electerm logo");
    Pixels::from_rgba(w, h, rgba)
}
pub fn watermark(w: f32) -> El {
    static MARK: LazyLock<Pixels> =
        LazyLock::new(|| image(include_bytes!("../assets/electerm-watermark.png")));
    let w = w.min(766.);
    el().size(w, w * 266. / 766.).pixels(&MARK)
}

// The original CSS uses elliptical corner radii 60/40/30/70% and
// 60/30/70/40%. Rune's ordinary rounded rectangle has circular corners.
fn silhouette([w, h]: [f32; 2], _: f32) -> rune::Shape {
    use rune::{Path, Shape, ShapeGradient};
    let pt = |x: f32, y: f32| [x * w, y * h];
    let path = Path::new()
        .move_to(pt(0., 0.6))
        .cubic_to(pt(0., 0.269), pt(0.269, 0.), pt(0.6, 0.))
        .cubic_to(pt(0.821, 0.), pt(1., 0.134), pt(1., 0.3))
        .cubic_to(pt(1., 0.687), pt(0.866, 1.), pt(0.7, 1.))
        .cubic_to(pt(0.313, 1.), pt(0., 0.821), pt(0., 0.6))
        .close();
    Shape::new().fill_path_gradient(
        &path,
        ShapeGradient::linear(
            pt(0., 1.),
            pt(1., 0.),
            [(0., c(PRIMARY)), (1., c(0x0099cc))],
        ),
    )
}
pub fn logo() -> El {
    static WORDMARK: LazyLock<Pixels> =
        LazyLock::new(|| image(include_bytes!("../assets/electerm.png")));
    row()
        .size(356., 149.)
        .center_y()
        .gap(5.)
        .child(
            row()
                .size(305., 149.)
                .center()
                .child(
                    rune::canvas_with(silhouette)
                        .absolute(0., 0.)
                        .w_full()
                        .h_full(),
                )
                .child(
                    el().size(230., 80.)
                        .pixels(&WORDMARK)
                        .pixels_tint(c(0xbbbbbb)),
                ),
        )
        .child(
            row()
                .size(46., 22.)
                .center()
                .radius(3.)
                .fill(c(PRIMARY))
                .child(label(env!("CARGO_PKG_VERSION"), 12., 550., 0xffffff)),
        )
}
