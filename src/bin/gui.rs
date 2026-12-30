#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, FontFamily, FontId, IconData, Margin, Popup,
    PopupCloseBehavior, Pos2, Rect, RichText, ScrollArea, Sense, Shadow, Stroke, StrokeKind,
    TextEdit, TextStyle, TextureHandle, TextureOptions, Vec2, text::LayoutJob,
};
use quickheader::cache;
use quickheader::symserver::DEFAULT_SYMBOL_SERVER;
use quickheader::winbindex::Arch;
use quickheader::{
    GenerateRequest, SourceSpec, TypeEntry, generate_from_pdb_bytes, list_types_from_pdb_bytes,
    parse_type_list, resolve_pdb_source,
};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

// Warm charcoal pixel-art palette (neutral greys + muted ochre/sage/steel)
mod pal {
    use eframe::egui::Color32;

    pub const BG_PANEL: Color32 = Color32::from_rgb(0x25, 0x25, 0x26);
    pub const BG_SURFACE: Color32 = Color32::from_rgb(0x32, 0x32, 0x33);
    pub const BG_SURFACE_HI: Color32 = Color32::from_rgb(0x3e, 0x3e, 0x40);
    pub const BG_INPUT: Color32 = Color32::from_rgb(0x1b, 0x1b, 0x1c);
    pub const BG_ROW_ALT: Color32 = Color32::from_rgb(0x21, 0x21, 0x22);
    pub const BG_ROW_SEL: Color32 = Color32::from_rgb(0x2a, 0x37, 0x2a);

    pub const EDITOR_BG: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
    pub const EDITOR_GUTTER: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
    pub const EDITOR_GUTTER_BORDER: Color32 = Color32::from_rgb(0x2b, 0x2b, 0x2b);
    pub const EDITOR_LINE_HI: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);
    pub const EDITOR_LINENO: Color32 = Color32::from_rgb(0x6e, 0x76, 0x81);
    pub const EDITOR_LINENO_ACT: Color32 = Color32::from_rgb(0xc6, 0xc6, 0xc6);
    pub const EDITOR_FIND_BG: Color32 = Color32::from_rgb(0x47, 0x38, 0x1d);
    pub const EDITOR_FIND_ACT: Color32 = Color32::from_rgb(0xd4, 0x94, 0x2a);
    pub const EDITOR_GUIDE: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3a);
    pub const EDITOR_GUIDE_ACT: Color32 = Color32::from_rgb(0x70, 0x70, 0x70);

    pub const SYN_TEXT: Color32 = Color32::from_rgb(0xd4, 0xd4, 0xd4);
    pub const SYN_KW: Color32 = Color32::from_rgb(0xc5, 0x86, 0xc0);
    pub const SYN_TYPE: Color32 = Color32::from_rgb(0x56, 0x9c, 0xd6);
    pub const SYN_TAG: Color32 = Color32::from_rgb(0x4e, 0xc9, 0xb0);
    pub const SYN_NUM: Color32 = Color32::from_rgb(0xb5, 0xce, 0xa8);
    pub const SYN_COMMENT: Color32 = Color32::from_rgb(0x6a, 0x99, 0x55);
    pub const SYN_PREPROC: Color32 = Color32::from_rgb(0xc5, 0x86, 0xc0);

    pub const INK: Color32 = Color32::from_rgb(0x0a, 0x0a, 0x0a);
    pub const BORDER: Color32 = Color32::from_rgb(0x4c, 0x4c, 0x4c);
    pub const BEVEL_HI: Color32 = Color32::from_rgb(0x6c, 0x6c, 0x6c);
    pub const BEVEL_LO: Color32 = Color32::from_rgb(0x18, 0x18, 0x18);

    pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe1, 0xd3);
    pub const TEXT_DIM: Color32 = Color32::from_rgb(0x90, 0x8c, 0x82);

    pub const SAGE: Color32 = Color32::from_rgb(0x7e, 0xad, 0x72);
    pub const SAGE_BG: Color32 = Color32::from_rgb(0x3c, 0x5c, 0x36);
    pub const SAGE_HI: Color32 = Color32::from_rgb(0x49, 0x70, 0x42);
    pub const SAGE_LO: Color32 = Color32::from_rgb(0x21, 0x33, 0x1e);
    pub const SAGE_BADGE_BG: Color32 = Color32::from_rgb(0x22, 0x30, 0x20);

    pub const OCHRE: Color32 = Color32::from_rgb(0xd9, 0xa0, 0x66);
    pub const OCHRE_BG: Color32 = Color32::from_rgb(0x33, 0x28, 0x1c);

    pub const STEEL: Color32 = Color32::from_rgb(0x7d, 0xa8, 0xc9);
    pub const STEEL_BG: Color32 = Color32::from_rgb(0x1e, 0x2a, 0x33);

    pub const BRICK: Color32 = Color32::from_rgb(0xcf, 0x78, 0x78);
    pub const BRICK_BG: Color32 = Color32::from_rgb(0x33, 0x1d, 0x1d);
}

// 16x16 classic floppy-disk header icon
const LOGO_SPRITE: [&str; 16] = [
    ".iiiiiiiiiiii...",
    "iwwwwwwwwwwwgi..",
    "iwiiiiiiiiwwggi.",
    "iwibbbbbbiwwwggi",
    "iwibbbwwbiwwwggi",
    "iwibbbwwbiwwwggi",
    "iwiiiiiiiiwwwggi",
    "iwwwwwwwwwwwwggi",
    "iwwwwwwwwwwwwggi",
    "iwllllllllllwggi",
    "iwlccccccccclggi",
    "iwlclllllllclggi",
    "iwlclllllllclggi",
    "iwlccccccccclggi",
    "iwwwwwwwwwwwwggi",
    ".iiiiiiiiiiiiii.",
];

// 20x20 pixel floppy disk empty-state icon
const EMPTY_SPRITE: [&str; 20] = [
    ".iiiiiiiiiiiiiii....",
    "igggggggggggggggi...",
    "igwiiiiiiiiiiigggi..",
    "igwibbbbbbbbiggggg..",
    "igwibbbbbbwwigggggi.",
    "igwibbbbbbwwigggggi.",
    "igwibbbbbbwwigggggi.",
    "igwiiiiiiiiiiiggggi.",
    "igggggggggggggggggi.",
    "igggggggggggggggggi.",
    "igwlllllllllllllwgi.",
    "igwlaaaaaaaaaaaawgi.",
    "igwlggggggggggggwgi.",
    "igwlggllllllllggwgi.",
    "igwlggggggggggggwgi.",
    "igwlggllllllggggwgi.",
    "igwlggggggggggggwgi.",
    "igwlllllllllllllwgi.",
    "igggggggggggggggggi.",
    ".iiiiiiiiiiiiiiiii..",
];

fn sprite_color(ch: char) -> Color32 {
    match ch {
        'i' => pal::INK,
        'g' => Color32::from_rgb(0x46, 0x46, 0x46),
        'w' => Color32::from_rgb(0x66, 0x66, 0x66),
        'b' => Color32::from_rgb(0xb8, 0xb2, 0xa2),
        'l' => pal::TEXT,
        'c' => pal::SAGE,
        'a' => pal::OCHRE,
        _ => Color32::TRANSPARENT,
    }
}

fn rasterize_sprite(rows: &[&str], scale: usize) -> ColorImage {
    let h = rows.len();
    let w = rows.first().map(|r| r.len()).unwrap_or(0);
    let mut pixels = vec![Color32::TRANSPARENT; (w * scale) * (h * scale)];
    for (y, row) in rows.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            let color = sprite_color(ch);
            for dy in 0..scale {
                for dx in 0..scale {
                    let px = x * scale + dx;
                    let py = y * scale + dy;
                    pixels[py * (w * scale) + px] = color;
                }
            }
        }
    }
    ColorImage::new([w * scale, h * scale], pixels)
}

fn title_glyph(ch: char) -> &'static [&'static str] {
    match ch {
        'Q' => &[
            ".###.",
            "#...#",
            "#...#",
            "#...#",
            "#.#.#",
            "#..#.",
            ".##.#",
            "....#",
        ],
        'u' => &[
            "....",
            "....",
            "#..#",
            "#..#",
            "#..#",
            "#..#",
            ".###",
            "....",
        ],
        'i' => &[
            "#",
            ".",
            "#",
            "#",
            "#",
            "#",
            "#",
            ".",
        ],
        'c' => &[
            "....",
            "....",
            ".###",
            "#...",
            "#...",
            "#...",
            ".###",
            "....",
        ],
        'k' => &[
            "#...",
            "#...",
            "#..#",
            "#.#.",
            "##..",
            "#.#.",
            "#..#",
            "....",
        ],
        'H' => &[
            "#...#",
            "#...#",
            "#...#",
            "#####",
            "#...#",
            "#...#",
            "#...#",
            ".....",
        ],
        'e' => &[
            "....",
            "....",
            ".##.",
            "#..#",
            "####",
            "#...",
            ".###",
            "....",
        ],
        'a' => &[
            "....",
            "....",
            ".###",
            "...#",
            ".###",
            "#..#",
            ".###",
            "....",
        ],
        'd' => &[
            "...#",
            "...#",
            ".###",
            "#..#",
            "#..#",
            "#..#",
            ".###",
            "....",
        ],
        'r' => &[
            "...",
            "...",
            "#.#",
            "##.",
            "#..",
            "#..",
            "#..",
            "...",
        ],
        _ => &["."],
    }
}

/// Builds a crisp outlined + vertically-shaded pixel-art wordmark for "QuickHeader".
fn rasterize_title_sprite(scale: usize) -> ColorImage {
    const WORD: &str = "QuickHeader";
    const SPLIT_AT: usize = 5; // "Quick" | "Header"
    const GLYPH_H: usize = 8;

    let glyphs: Vec<&[&str]> = WORD.chars().map(title_glyph).collect();
    let total_glyph_w: usize = glyphs
        .iter()
        .map(|g| g[0].len())
        .sum::<usize>()
        + glyphs.len().saturating_sub(1);

    // Padding: 1px outline on all sides + 1px extra drop shadow on bottom/right
    let base_w = total_glyph_w + 3;
    let base_h = GLYPH_H + 3;

    // 0 = empty, 1 = "Quick", 2 = "Header"
    let mut mask = vec![0u8; base_w * base_h];
    let mut cur_x = 1usize;
    for (gi, glyph) in glyphs.iter().enumerate() {
        let group = if gi < SPLIT_AT { 1u8 } else { 2u8 };
        let gw = glyph[0].len();
        for (ry, row) in glyph.iter().enumerate() {
            for (rx, ch) in row.chars().enumerate() {
                if ch == '#' {
                    mask[(ry + 1) * base_w + (cur_x + rx)] = group;
                }
            }
        }
        cur_x += gw + 1;
    }

    let get_mask = |x: isize, y: isize| -> u8 {
        if x < 0 || y < 0 || x >= base_w as isize || y >= base_h as isize {
            0
        } else {
            mask[y as usize * base_w + x as usize]
        }
    };

    let mut base_pixels = vec![Color32::TRANSPARENT; base_w * base_h];
    for y in 0..base_h {
        for x in 0..base_w {
            let m = get_mask(x as isize, y as isize);
            if m != 0 {
                // Simple 3-band vertical pixel shading
                let color = if m == 1 {
                    match y {
                        0..=2 => Color32::from_rgb(0xf4, 0xef, 0xe2),
                        3..=5 => pal::TEXT,
                        _ => Color32::from_rgb(0xc2, 0xba, 0xa6),
                    }
                } else {
                    match y {
                        0..=2 => Color32::from_rgb(0x9b, 0xc7, 0x8e),
                        3..=5 => pal::SAGE,
                        _ => Color32::from_rgb(0x58, 0x7f, 0x4f),
                    }
                };
                base_pixels[y * base_w + x] = color;
            } else {
                let xi = x as isize;
                let yi = y as isize;
                let touches_outline = get_mask(xi - 1, yi) != 0
                    || get_mask(xi + 1, yi) != 0
                    || get_mask(xi, yi - 1) != 0
                    || get_mask(xi, yi + 1) != 0;
                let is_shadow = get_mask(xi - 1, yi - 1) != 0
                    || get_mask(xi - 2, yi - 1) != 0
                    || get_mask(xi - 1, yi - 2) != 0;
                if touches_outline || is_shadow {
                    base_pixels[y * base_w + x] = pal::INK;
                }
            }
        }
    }

    let out_w = base_w * scale;
    let out_h = base_h * scale;
    let mut pixels = vec![Color32::TRANSPARENT; out_w * out_h];
    for y in 0..base_h {
        for x in 0..base_w {
            let c = base_pixels[y * base_w + x];
            for dy in 0..scale {
                for dx in 0..scale {
                    pixels[(y * scale + dy) * out_w + (x * scale + dx)] = c;
                }
            }
        }
    }
    ColorImage::new([out_w, out_h], pixels)
}

fn make_window_icon() -> Arc<IconData> {
    let img = rasterize_sprite(&LOGO_SPRITE, 2);
    let mut rgba = Vec::with_capacity(img.pixels().len() * 4);
    for p in img.pixels() {
        rgba.extend_from_slice(&[p.r(), p.g(), p.b(), p.a()]);
    }
    Arc::new(IconData {
        rgba,
        width: img.width() as u32,
        height: img.height() as u32,
    })
}

fn apply_pixel_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 7.0);
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.window_margin = Margin::same(10);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.scroll.bar_width = 12.0;
    style.spacing.scroll.bar_inner_margin = 2.0;

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(20.0, FontFamily::Monospace),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(14.0, FontFamily::Monospace));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::new(13.5, FontFamily::Monospace));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::new(12.5, FontFamily::Monospace));
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(14.5, FontFamily::Monospace),
    );

    let mut v = egui::Visuals::dark();
    v.dark_mode = true;
    v.panel_fill = pal::BG_PANEL;
    v.window_fill = pal::BG_PANEL;
    v.extreme_bg_color = pal::BG_INPUT;
    v.faint_bg_color = pal::BG_ROW_ALT;
    v.override_text_color = Some(pal::TEXT);

    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.window_stroke = Stroke::new(2.0, pal::BORDER);
    v.window_shadow = Shadow {
        offset: [3, 3],
        blur: 0,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(0, 0, 0, 170),
    };
    v.popup_shadow = Shadow {
        offset: [3, 3],
        blur: 0,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(0, 0, 0, 190),
    };

    v.selection.bg_fill = pal::SAGE_BG;
    v.selection.stroke = Stroke::new(1.0, pal::SAGE);
    v.hyperlink_color = pal::STEEL;
    v.warn_fg_color = pal::OCHRE;
    v.error_fg_color = pal::BRICK;

    let set_widget = |w: &mut egui::style::WidgetVisuals,
                      bg: Color32,
                      stroke: Stroke,
                      fg: Color32| {
        w.bg_fill = bg;
        w.weak_bg_fill = bg;
        w.bg_stroke = stroke;
        w.corner_radius = CornerRadius::ZERO;
        w.fg_stroke = Stroke::new(1.5, fg);
        w.expansion = 0.0;
    };

    set_widget(
        &mut v.widgets.noninteractive,
        pal::BG_PANEL,
        Stroke::new(1.0, pal::BORDER),
        pal::TEXT_DIM,
    );
    set_widget(
        &mut v.widgets.inactive,
        pal::BG_SURFACE,
        Stroke::new(1.0, pal::BORDER),
        pal::TEXT,
    );
    set_widget(
        &mut v.widgets.hovered,
        pal::BG_SURFACE_HI,
        Stroke::new(1.0, pal::BEVEL_HI),
        pal::TEXT,
    );
    set_widget(
        &mut v.widgets.active,
        pal::SAGE_BG,
        Stroke::new(1.0, pal::SAGE),
        pal::TEXT,
    );
    set_widget(
        &mut v.widgets.open,
        pal::BG_SURFACE_HI,
        Stroke::new(1.0, pal::BEVEL_HI),
        pal::TEXT,
    );

    style.visuals = v;
    ctx.set_style_of(egui::Theme::Dark, style);
}

/// Clean 2px etched bevel groove divider (like Aseprite / classic pixel editors).
fn draw_bevel_divider(ui: &mut egui::Ui) {
    let width = ui.available_width().max(4.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 4.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(
        Rect::from_min_size(Pos2::new(rect.left(), rect.top() + 1.0), Vec2::new(rect.width(), 1.0)),
        CornerRadius::ZERO,
        pal::INK,
    );
    p.rect_filled(
        Rect::from_min_size(Pos2::new(rect.left(), rect.top() + 2.0), Vec2::new(rect.width(), 1.0)),
        CornerRadius::ZERO,
        Color32::from_rgb(0x3a, 0x3a, 0x3a),
    );
}

/// Classic 3D beveled pixel button with crisp 1px black outline.
fn pixel_button(
    ui: &mut egui::Ui,
    label: &str,
    size: Vec2,
    fill: Color32,
    fill_hover: Color32,
    bevel_hi: Color32,
    bevel_lo: Color32,
    text_color: Color32,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let painter = ui.painter();

    let pressed = enabled && resp.is_pointer_button_down_on();
    let hovered = enabled && resp.hovered();

    let bg = if !enabled {
        pal::BG_ROW_ALT
    } else if pressed {
        bevel_lo
    } else if hovered {
        fill_hover
    } else {
        fill
    };
    let fg = if enabled { text_color } else { pal::TEXT_DIM };
    let (top_c, bot_c) = if !enabled {
        (pal::BORDER, pal::INK)
    } else if pressed {
        (pal::INK, bevel_hi)
    } else {
        (bevel_hi, bevel_lo)
    };

    painter.rect_filled(rect, CornerRadius::ZERO, bg);
    // 2px top + left bevel
    painter.rect_filled(
        Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + 2.0)),
        CornerRadius::ZERO,
        top_c,
    );
    painter.rect_filled(
        Rect::from_min_max(rect.min, Pos2::new(rect.left() + 2.0, rect.bottom())),
        CornerRadius::ZERO,
        top_c,
    );
    // 2px bottom + right bevel
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 2.0), rect.max),
        CornerRadius::ZERO,
        bot_c,
    );
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(rect.right() - 2.0, rect.top()), rect.max),
        CornerRadius::ZERO,
        bot_c,
    );
    // Outer 1px pixel ink border
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, pal::INK),
        StrokeKind::Outside,
    );

    let text_shift = if pressed { Vec2::splat(1.0) } else { Vec2::ZERO };
    painter.text(
        rect.center() + text_shift,
        egui::Align2::CENTER_CENTER,
        label,
        FontId::new(13.5, FontFamily::Monospace),
        fg,
    );
    resp
}

/// Chunky 16x16 pixel checkbox with staircase checkmark.
fn draw_pixel_checkbox(ui: &mut egui::Ui, checked: bool) -> egui::Response {
    let side = 16.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();

    let bg = if checked { pal::SAGE_BG } else { pal::BG_INPUT };
    let border = if checked {
        pal::SAGE
    } else if hovered {
        pal::BEVEL_HI
    } else {
        pal::BORDER
    };

    p.rect_filled(rect, CornerRadius::ZERO, bg);
    p.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );

    if checked {
        let c = pal::TEXT;
        let ox = rect.left() + 2.0;
        let oy = rect.top() + 3.0;
        let px = 2.0;
        for (gx, gy) in [
            (0.0, 2.0),
            (1.0, 3.0),
            (2.0, 2.0),
            (3.0, 1.0),
            (4.0, 0.0),
        ] {
            p.rect_filled(
                Rect::from_min_size(Pos2::new(ox + gx * px, oy + gy * px), Vec2::splat(px)),
                CornerRadius::ZERO,
                c,
            );
        }
    }
    resp
}

fn draw_pixel_magnifier(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    let p = ui.painter();
    let c = pal::TEXT_DIM;
    let ox = rect.left() + 1.0;
    let oy = rect.top() + 1.0;
    let s = 2.0;
    for (gx, gy) in [
        (1, 0), (2, 0), (3, 0),
        (0, 1), (4, 1),
        (0, 2), (4, 2),
        (1, 3), (2, 3), (3, 3),
        (4, 4), (5, 5), (6, 6),
    ] {
        p.rect_filled(
            Rect::from_min_size(Pos2::new(ox + gx as f32 * s, oy + gy as f32 * s), Vec2::splat(s)),
            CornerRadius::ZERO,
            c,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceMode {
    Build,
    LocalPe,
    LocalPdb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchChoice {
    Auto,
    X64,
    X86,
    Arm64,
}

impl ArchChoice {
    fn label(self) -> &'static str {
        match self {
            ArchChoice::Auto => "Auto (from PE)",
            ArchChoice::X64 => "x64",
            ArchChoice::X86 => "x86",
            ArchChoice::Arm64 => "arm64",
        }
    }

    fn into_opt(self) -> Option<Arch> {
        match self {
            ArchChoice::Auto => None,
            ArchChoice::X64 => Some(Arch::X64),
            ArchChoice::X86 => Some(Arch::X86),
            ArchChoice::Arm64 => Some(Arch::Arm64),
        }
    }
}

struct CachedPdb {
    path: PathBuf,
    label: String,
    bytes: Vec<u8>,
}

enum WorkerMsg {
    Status(String),
    TypesLoaded {
        pdb_cache: CachedPdb,
        types: Vec<TypeEntry>,
        elapsed_ms: f64,
    },
    Done {
        header: String,
        resolved_names: Vec<String>,
        pdb_label: String,
        elapsed_ms: f64,
        arch: Arch,
        pdb_cache: Option<CachedPdb>,
        types: Option<Vec<TypeEntry>>,
    },
    Error(String),
}

struct QuickHeaderApp {
    logo_tex: Option<TextureHandle>,
    title_tex: Option<TextureHandle>,
    empty_tex: Option<TextureHandle>,
    theme_applied: bool,

    mode: SourceMode,
    build: String,
    module: String,
    pe_path: String,
    pdb_path: String,
    arch: ArchChoice,
    follow_pointers: bool,
    include_offsets: bool,
    use_cache: bool,
    symbol_server: String,
    cache_dir: String,

    selected_types: Vec<String>,
    selected_set: HashSet<String>,
    type_catalog: Vec<TypeEntry>,
    loaded_pdb_label: String,
    type_search: String,
    last_search_query: String,
    filtered_indices: Vec<usize>,
    focus_search_next_frame: bool,
    popup_was_open: bool,
    dropdown_list_focused: bool,
    dropdown_active_row: usize,
    dropdown_scroll_to_active: bool,
    dropdown_scroll_y: f32,

    running: bool,
    status: String,
    error: Option<String>,
    rx: Option<Receiver<WorkerMsg>>,
    mem_pdb: Option<CachedPdb>,

    output: String,
    output_dirty: bool,
    output_rev: u64,
    output_line_starts: Vec<usize>,
    output_indent_levels: Vec<u16>,
    cached_galley: Option<(u64, String, usize, Arc<egui::Galley>)>,
    search_cache_key: (u64, String),
    search_matches: Vec<(usize, usize)>,
    current_match_idx: usize,
    pending_jump_to_match: bool,
    editor_read_only: bool,
    show_line_numbers: bool,
    show_indent_guides: bool,
    block_cursor: bool,
    editor_cursor_line: usize,
    editor_cursor_col: usize,
    editor_tab_name: String,
    focus_find_next_frame: bool,
    summary: String,
    search: String,
    copied_until: Option<Instant>,
}

impl Default for QuickHeaderApp {
    fn default() -> Self {
        let mut selected_set = HashSet::new();
        selected_set.insert("_EPROCESS".to_string());
        Self {
            logo_tex: None,
            title_tex: None,
            empty_tex: None,
            theme_applied: false,

            mode: SourceMode::Build,
            build: "26100".to_string(),
            module: "ntoskrnl.exe".to_string(),
            pe_path: String::new(),
            pdb_path: String::new(),
            arch: ArchChoice::X64,
            follow_pointers: false,
            include_offsets: true,
            use_cache: true,
            symbol_server: DEFAULT_SYMBOL_SERVER.to_string(),
            cache_dir: cache::default_cache_dir().display().to_string(),

            selected_types: vec!["_EPROCESS".to_string()],
            selected_set,
            type_catalog: Vec::new(),
            loaded_pdb_label: String::new(),
            type_search: String::new(),
            last_search_query: String::new(),
            filtered_indices: Vec::new(),
            focus_search_next_frame: false,
            popup_was_open: false,
            dropdown_list_focused: false,
            dropdown_active_row: 0,
            dropdown_scroll_to_active: false,
            dropdown_scroll_y: 0.0,

            running: false,
            status: "Ready".to_string(),
            error: None,
            rx: None,
            mem_pdb: None,

            output: String::new(),
            output_dirty: false,
            output_rev: 0,
            output_line_starts: vec![0],
            output_indent_levels: vec![0],
            cached_galley: None,
            search_cache_key: (u64::MAX, String::new()),
            search_matches: Vec::new(),
            current_match_idx: 0,
            pending_jump_to_match: false,
            editor_read_only: true,
            show_line_numbers: true,
            show_indent_guides: true,
            block_cursor: false,
            editor_cursor_line: 1,
            editor_cursor_col: 1,
            editor_tab_name: String::new(),
            focus_find_next_frame: false,
            summary: String::new(),
            search: String::new(),
            copied_until: None,
        }
    }
}

impl QuickHeaderApp {
    fn ensure_assets(&mut self, ctx: &egui::Context) {
        if !self.theme_applied {
            apply_pixel_theme(ctx);
            self.theme_applied = true;
        }
        if self.logo_tex.is_none() {
            let img = rasterize_sprite(&LOGO_SPRITE, 3);
            self.logo_tex = Some(ctx.load_texture("logo_sprite", img, TextureOptions::NEAREST));
        }
        if self.title_tex.is_none() {
            let img = rasterize_title_sprite(1);
            self.title_tex = Some(ctx.load_texture("title_sprite", img, TextureOptions::NEAREST));
        }
        if self.empty_tex.is_none() {
            let img = rasterize_sprite(&EMPTY_SPRITE, 4);
            self.empty_tex = Some(ctx.load_texture("empty_sprite", img, TextureOptions::NEAREST));
        }
    }

    fn toggle_type(&mut self, name: &str) {
        if self.selected_set.contains(name) {
            self.selected_set.remove(name);
            self.selected_types.retain(|t| t != name);
        } else {
            self.selected_set.insert(name.to_string());
            self.selected_types.push(name.to_string());
        }
    }

    fn clear_selected_types(&mut self) {
        self.selected_types.clear();
        self.selected_set.clear();
    }

    fn set_catalog(&mut self, types: Vec<TypeEntry>, label: String) {
        self.type_catalog = types;
        self.loaded_pdb_label = label;
        self.last_search_query.clear();
        self.rebuild_type_filter();
    }

    fn rebuild_type_filter(&mut self) {
        let needle = self.type_search.trim().to_ascii_lowercase();
        self.last_search_query = self.type_search.clone();
        self.filtered_indices.clear();
        self.dropdown_active_row = 0;
        self.dropdown_scroll_to_active = true;

        if needle.is_empty() {
            self.filtered_indices.extend(0..self.type_catalog.len());
            return;
        }

        let needle_no_us = needle.strip_prefix('_').unwrap_or(&needle);
        let mut prefix_hits = Vec::new();
        let mut sub_hits = Vec::new();

        for (i, entry) in self.type_catalog.iter().enumerate() {
            let nl = entry.name_lower.as_str();
            let nl_no_us = nl.strip_prefix('_').unwrap_or(nl);
            if nl.starts_with(&needle) || nl_no_us.starts_with(needle_no_us) {
                prefix_hits.push(i);
            } else if nl.contains(&needle) {
                sub_hits.push(i);
            }
        }

        self.filtered_indices
            .reserve(prefix_hits.len() + sub_hits.len());
        self.filtered_indices.extend(prefix_hits);
        self.filtered_indices.extend(sub_hits);
    }

    fn build_source(&mut self) -> Option<SourceSpec> {
        match self.mode {
            SourceMode::Build => {
                let build = self.build.trim().to_string();
                let module = self.module.trim().to_string();
                if build.is_empty() {
                    self.error = Some("Enter a Windows build number.".to_string());
                    return None;
                }
                if module.is_empty() {
                    self.error = Some("Enter a module filename (e.g. ntoskrnl.exe).".to_string());
                    return None;
                }
                Some(SourceSpec::Winbindex { build, module })
            }
            SourceMode::LocalPe => {
                let p = self.pe_path.trim();
                if p.is_empty() {
                    self.error = Some("Choose a local PE file.".to_string());
                    return None;
                }
                Some(SourceSpec::LocalPe {
                    path: PathBuf::from(p),
                })
            }
            SourceMode::LocalPdb => {
                let p = self.pdb_path.trim();
                if p.is_empty() {
                    self.error = Some("Choose a local PDB file.".to_string());
                    return None;
                }
                Some(SourceSpec::LocalPdb {
                    path: PathBuf::from(p),
                })
            }
        }
    }

    fn build_request(&mut self, raw_types: Vec<String>) -> Option<GenerateRequest> {
        let source = self.build_source()?;
        let arch = match self.mode {
            SourceMode::LocalPe => self.arch.into_opt(),
            _ => Some(self.arch.into_opt().unwrap_or(Arch::X64)),
        };
        let cache_dir = if self.cache_dir.trim().is_empty() {
            cache::default_cache_dir()
        } else {
            PathBuf::from(self.cache_dir.trim())
        };
        let symbol_server = if self.symbol_server.trim().is_empty() {
            DEFAULT_SYMBOL_SERVER.to_string()
        } else {
            self.symbol_server.trim().to_string()
        };

        Some(GenerateRequest {
            source,
            raw_types,
            arch,
            symbol_server,
            cache_dir,
            use_cache: self.use_cache,
            follow_pointers: self.follow_pointers,
            include_offsets: self.include_offsets,
        })
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let mut finished = false;
        let mut pending_catalog: Option<(Vec<TypeEntry>, String)> = None;
        if let Some(rx) = &self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    WorkerMsg::Status(s) => self.status = s,
                    WorkerMsg::TypesLoaded {
                        pdb_cache,
                        types,
                        elapsed_ms,
                    } => {
                        let count = types.len();
                        let label = pdb_cache.label.clone();
                        pending_catalog = Some((types, label));
                        self.mem_pdb = Some(pdb_cache);
                        self.status = format!("Loaded {count} types ({elapsed_ms:.1} ms)");
                        self.error = None;
                        self.running = false;
                        finished = true;
                    }
                    WorkerMsg::Done {
                        header,
                        resolved_names,
                        pdb_label,
                        elapsed_ms,
                        arch,
                        pdb_cache,
                        types,
                    } => {
                        let kb = header.len() as f64 / 1024.0;
                        let count = resolved_names.len();
                        let type_word = if count == 1 { "type" } else { "types" };
                        self.summary = format!(
                            "{count} {type_word}  |  {kb:.1} KB  |  {elapsed_ms:.1} ms  |  {}",
                            arch.label()
                        );
                        self.status = format!("Done in {elapsed_ms:.1} ms");
                        self.error = None;
                        self.editor_tab_name = if count == 1 {
                            format!("{}.h", resolved_names[0])
                        } else {
                            "types.h".to_string()
                        };
                        self.output = header;
                        self.output_dirty = false;
                        self.output_rev = self.output_rev.wrapping_add(1);
                        self.output_line_starts = compute_line_starts(&self.output);
                        self.output_indent_levels = compute_indent_levels(&self.output);
                        self.cached_galley = None;
                        self.search_cache_key = (u64::MAX, String::new());
                        self.search_matches.clear();
                        self.current_match_idx = 0;
                        self.pending_jump_to_match = false;
                        self.editor_cursor_line = 1;
                        self.editor_cursor_col = 1;
                        if let Some(list) = types {
                            pending_catalog = Some((list, pdb_label));
                        }
                        if let Some(c) = pdb_cache {
                            self.mem_pdb = Some(c);
                        }
                        self.running = false;
                        finished = true;
                    }
                    WorkerMsg::Error(e) => {
                        self.error = Some(e);
                        self.status = "Failed".to_string();
                        self.running = false;
                        finished = true;
                    }
                }
            }
        }
        if let Some((types, label)) = pending_catalog {
            self.set_catalog(types, label);
        }
        if finished {
            self.rx = None;
        }
        if self.running {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn start_load_types(&mut self, ctx: &egui::Context) {
        if self.running {
            return;
        }
        let Some(req) = self.build_request(vec!["_LIST_ENTRY".to_string()]) else {
            return;
        };

        let cached_pdb = self.mem_pdb.take();
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();

        self.running = true;
        self.error = None;
        self.status = "Loading types...".to_string();
        self.rx = Some(rx);

        thread::spawn(move || {
            let start = Instant::now();
            let result = (|| -> anyhow::Result<WorkerMsg> {
                let (pdb_path, _arch, pdb_label, _banner) =
                    resolve_pdb_source(&req, &req.raw_types, |msg| {
                        let _ = tx.send(WorkerMsg::Status(msg.to_string()));
                        ctx_clone.request_repaint();
                    })?;

                let pdb_bytes = match cached_pdb {
                    Some(c) if c.path == pdb_path && req.use_cache => c.bytes,
                    _ => {
                        let _ = tx.send(WorkerMsg::Status("Reading PDB...".to_string()));
                        ctx_clone.request_repaint();
                        fs::read(&pdb_path)?
                    }
                };

                let _ = tx.send(WorkerMsg::Status("Indexing types...".to_string()));
                ctx_clone.request_repaint();
                let types = list_types_from_pdb_bytes(&pdb_bytes)?;

                Ok(WorkerMsg::TypesLoaded {
                    pdb_cache: CachedPdb {
                        path: pdb_path,
                        label: pdb_label,
                        bytes: pdb_bytes,
                    },
                    types,
                    elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                })
            })();

            match result {
                Ok(msg) => {
                    let _ = tx.send(msg);
                }
                Err(err) => {
                    let _ = tx.send(WorkerMsg::Error(format!("{err:#}")));
                }
            }
            ctx_clone.request_repaint();
        });
    }

    fn start_generate(&mut self, ctx: &egui::Context) {
        if self.running {
            return;
        }
        if self.selected_types.is_empty() {
            self.error = Some("Select at least one type from the dropdown.".to_string());
            return;
        }
        let Some(req) = self.build_request(self.selected_types.clone()) else {
            return;
        };

        let cached_pdb = self.mem_pdb.take();
        let need_catalog = self.type_catalog.is_empty();
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();

        self.running = true;
        self.error = None;
        self.status = "Starting...".to_string();
        self.rx = Some(rx);

        thread::spawn(move || {
            let start = Instant::now();
            let result = (|| -> anyhow::Result<WorkerMsg> {
                let requested_types = parse_type_list(&req.raw_types)?;
                let (pdb_path, arch, pdb_label, banner) =
                    resolve_pdb_source(&req, &requested_types, |msg| {
                        let _ = tx.send(WorkerMsg::Status(msg.to_string()));
                        ctx_clone.request_repaint();
                    })?;

                let same_pdb = cached_pdb
                    .as_ref()
                    .is_some_and(|c| c.path == pdb_path && req.use_cache);
                let pdb_bytes = if same_pdb {
                    cached_pdb.unwrap().bytes
                } else {
                    let _ = tx.send(WorkerMsg::Status("Reading PDB...".to_string()));
                    ctx_clone.request_repaint();
                    fs::read(&pdb_path)?
                };

                let _ = tx.send(WorkerMsg::Status("Generating header...".to_string()));
                ctx_clone.request_repaint();

                let out = generate_from_pdb_bytes(
                    &pdb_bytes,
                    pdb_path.clone(),
                    pdb_label.clone(),
                    arch,
                    banner,
                    &requested_types,
                    req.follow_pointers,
                    req.include_offsets,
                )?;

                let types = if need_catalog || !same_pdb {
                    list_types_from_pdb_bytes(&pdb_bytes).ok()
                } else {
                    None
                };

                Ok(WorkerMsg::Done {
                    header: out.header,
                    resolved_names: out.resolved_names,
                    pdb_label: out.pdb_label,
                    elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                    arch: out.arch,
                    pdb_cache: Some(CachedPdb {
                        path: pdb_path,
                        label: pdb_label,
                        bytes: pdb_bytes,
                    }),
                    types,
                })
            })();

            match result {
                Ok(msg) => {
                    let _ = tx.send(msg);
                }
                Err(err) => {
                    let _ = tx.send(WorkerMsg::Error(format!("{err:#}")));
                }
            }
            ctx_clone.request_repaint();
        });
    }

    fn save_output(&mut self) {
        if self.output.is_empty() {
            return;
        }
        let default_name = self
            .selected_types
            .first()
            .map(|s| format!("{s}.h"))
            .unwrap_or_else(|| "types.h".to_string());
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("C header", &["h", "hpp"])
            .set_file_name(&default_name)
            .save_file()
        {
            match fs::write(&path, &self.output) {
                Ok(()) => {
                    self.output_dirty = false;
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        self.editor_tab_name = name.to_string();
                    }
                    self.status = format!("Saved -> {}", path.display());
                    self.error = None;
                }
                Err(err) => {
                    self.error = Some(format!("Failed to save {}: {err}", path.display()));
                }
            }
        }
    }

    fn show_type_picker(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Types").strong().color(pal::OCHRE).size(14.0));
            if !self.type_catalog.is_empty() {
                ui.label(
                    RichText::new(format!("({})", self.type_catalog.len()))
                        .size(12.5)
                        .color(pal::TEXT_DIM),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let lbl = if self.type_catalog.is_empty() {
                    "Load"
                } else {
                    "Reload"
                };
                if pixel_button(
                    ui,
                    lbl,
                    Vec2::new(66.0, 24.0),
                    pal::BG_SURFACE,
                    pal::BG_SURFACE_HI,
                    pal::BEVEL_HI,
                    pal::BEVEL_LO,
                    pal::TEXT,
                    !self.running,
                )
                .clicked()
                {
                    self.start_load_types(ctx);
                }
            });
        });

        let btn_text = match self.selected_types.len() {
            0 => "Select types...  v".to_string(),
            1 => format!("{}  v", self.selected_types[0]),
            n => format!("{} (+{})  v", self.selected_types[0], n - 1),
        };
        let btn_resp = pixel_button(
            ui,
            &btn_text,
            Vec2::new(ui.available_width(), 34.0),
            pal::BG_INPUT,
            pal::BG_SURFACE,
            pal::BEVEL_LO,
            pal::BEVEL_HI,
            pal::TEXT,
            true,
        );

        let popup_id = btn_resp.id.with("type_picker_popup");
        let is_open_now = Popup::is_id_open(ctx, popup_id);
        if is_open_now && !self.popup_was_open {
            self.focus_search_next_frame = true;
            self.dropdown_list_focused = false;
            self.dropdown_active_row = 0;
            self.dropdown_scroll_to_active = false;
            if self.filtered_indices.is_empty() && !self.type_catalog.is_empty() {
                self.rebuild_type_filter();
            }
        }
        if !is_open_now && self.popup_was_open {
            self.dropdown_list_focused = false;
        }
        self.popup_was_open = is_open_now;

        let popup_width = ui.available_width().clamp(440.0, 500.0);
        let mut close_popup = false;

        // `from_toggle_button_response` ensures popup starts CLOSED and toggles on click!
        Popup::from_toggle_button_response(&btn_resp)
            .id(popup_id)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(popup_width)
            .frame(
                egui::Frame::new()
                    .fill(pal::BG_PANEL)
                    .stroke(Stroke::new(2.0, pal::BORDER))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::same(10))
                    .shadow(Shadow {
                        offset: [4, 4],
                        blur: 0,
                        spread: 0,
                        color: Color32::from_rgba_unmultiplied(0, 0, 0, 200),
                    }),
            )
            .show(|ui| {
                let inner_w = popup_width - 20.0;
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);

                // Keyboard navigation:
                // - Tab toggles focus between search box and list
                // - ArrowUp / ArrowDown move active row when list is focused
                // - Space toggles the active row when list is focused
                let list_len = self.filtered_indices.len();
                let mut key_toggle_active = false;
                let tab_pressed = ctx.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
                });
                let shift_tab_pressed = ctx.input_mut(|i| {
                    i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab)
                });

                if tab_pressed || shift_tab_pressed {
                    if !self.dropdown_list_focused && list_len > 0 {
                        self.dropdown_list_focused = true;
                        self.dropdown_active_row = self.dropdown_active_row.min(list_len - 1);
                        self.dropdown_scroll_to_active = true;
                    } else {
                        self.dropdown_list_focused = false;
                        self.focus_search_next_frame = true;
                    }
                }

                if self.dropdown_list_focused && list_len > 0 {
                    let down = ctx.input_mut(|i| {
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                    });
                    let up = ctx.input_mut(|i| {
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)
                    });
                    let space = ctx.input_mut(|i| {
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Space)
                    });
                    if down {
                        self.dropdown_active_row =
                            (self.dropdown_active_row + 1).min(list_len - 1);
                        self.dropdown_scroll_to_active = true;
                    }
                    if up {
                        self.dropdown_active_row = self.dropdown_active_row.saturating_sub(1);
                        self.dropdown_scroll_to_active = true;
                    }
                    if space {
                        key_toggle_active = true;
                    }
                }

                // Search bar
                let search_border = if !self.dropdown_list_focused {
                    pal::BEVEL_HI
                } else {
                    pal::BORDER
                };
                egui::Frame::new()
                    .fill(pal::BG_INPUT)
                    .stroke(Stroke::new(1.0, search_border))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            draw_pixel_magnifier(ui);
                            let search_id = ui.scope_id().with("type_search_box");
                            let search_resp = ui.add(
                                TextEdit::singleline(&mut self.type_search)
                                    .id(search_id)
                                    .frame(egui::Frame::NONE)
                                    .font(FontId::new(15.5, FontFamily::Monospace))
                                    .text_color(pal::TEXT)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(if self.type_catalog.is_empty() {
                                        "load types or type a name..."
                                    } else {
                                        "search types... (Tab to pick)"
                                    }),
                            );
                            if self.focus_search_next_frame {
                                search_resp.request_focus();
                                self.focus_search_next_frame = false;
                            } else if self.dropdown_list_focused && search_resp.has_focus() {
                                search_resp.surrender_focus();
                            }
                            if search_resp.clicked() || search_resp.changed() {
                                self.dropdown_list_focused = false;
                            }
                        });
                    });

                if self.type_search != self.last_search_query {
                    self.rebuild_type_filter();
                }

                let query_trimmed = self.type_search.trim().to_string();
                let exact_in_catalog = !query_trimmed.is_empty()
                    && self
                        .type_catalog
                        .iter()
                        .any(|e| e.name.eq_ignore_ascii_case(&query_trimmed));

                if !query_trimmed.is_empty()
                    && !exact_in_catalog
                    && !self.selected_set.contains(&query_trimmed)
                {
                    ui.add_space(4.0);
                    if pixel_button(
                        ui,
                        &format!("+ Add \"{query_trimmed}\""),
                        Vec2::new(ui.available_width(), 28.0),
                        pal::SAGE_BG,
                        pal::SAGE_HI,
                        pal::SAGE,
                        pal::SAGE_LO,
                        pal::TEXT,
                        true,
                    )
                    .clicked()
                    {
                        self.toggle_type(&query_trimmed);
                    }
                }

                ui.add_space(4.0);
                draw_bevel_divider(ui);
                ui.add_space(4.0);

                if self.type_catalog.is_empty() {
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("No type list loaded yet.")
                                .size(14.0)
                                .color(pal::TEXT_DIM),
                        );
                        ui.add_space(8.0);
                        if pixel_button(
                            ui,
                            "Load types",
                            Vec2::new(136.0, 30.0),
                            pal::SAGE_BG,
                            pal::SAGE_HI,
                            pal::SAGE,
                            pal::SAGE_LO,
                            pal::TEXT,
                            !self.running,
                        )
                        .clicked()
                        {
                            self.start_load_types(ctx);
                        }
                    });
                    ui.add_space(10.0);
                } else {
                    let row_height = 30.0;
                    let max_h = 320.0;
                    let total = self.filtered_indices.len();
                    let mut toggle_name: Option<String> = None;
                    let mut clicked_row: Option<usize> = None;

                    if key_toggle_active && total > 0 {
                        let clamped = self.dropdown_active_row.min(total - 1);
                        let idx = self.filtered_indices[clamped];
                        toggle_name = Some(self.type_catalog[idx].name.clone());
                    }

                    let mut scroll_area = ScrollArea::vertical()
                        .id_salt("type_picker_scroll")
                        .max_height(max_h)
                        .auto_shrink([false, false]);

                    if self.dropdown_scroll_to_active && total > 0 {
                        let active = self.dropdown_active_row.min(total - 1);
                        let row_top = active as f32 * row_height;
                        let row_bot = row_top + row_height;
                        let mut target_y = self.dropdown_scroll_y;
                        if row_top < target_y {
                            target_y = row_top;
                        } else if row_bot > target_y + max_h {
                            target_y = (row_bot - max_h).max(0.0);
                        }
                        scroll_area = scroll_area.vertical_scroll_offset(target_y);
                        self.dropdown_scroll_to_active = false;
                    }

                    let sa_out = scroll_area.show_rows(ui, row_height, total, |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for row in range {
                            let idx = self.filtered_indices[row];
                            let entry = &self.type_catalog[idx];
                            let checked = self.selected_set.contains(&entry.name);
                            let is_active =
                                self.dropdown_list_focused && row == self.dropdown_active_row;

                            let row_width = ui.available_width();
                            let (row_rect, row_resp) = ui.allocate_exact_size(
                                Vec2::new(row_width, row_height),
                                Sense::click(),
                            );

                            let row_bg = if is_active && checked {
                                Color32::from_rgb(0x36, 0x48, 0x35)
                            } else if is_active {
                                pal::BG_SURFACE_HI
                            } else if checked {
                                pal::BG_ROW_SEL
                            } else if row_resp.hovered() {
                                pal::BG_SURFACE
                            } else if row % 2 == 1 {
                                pal::BG_ROW_ALT
                            } else {
                                pal::BG_INPUT
                            };
                            ui.painter()
                                .rect_filled(row_rect, CornerRadius::ZERO, row_bg);
                            if checked {
                                ui.painter().rect_filled(
                                    Rect::from_min_size(
                                        row_rect.min,
                                        Vec2::new(3.0, row_rect.height()),
                                    ),
                                    CornerRadius::ZERO,
                                    pal::SAGE,
                                );
                            }
                            if is_active {
                                ui.painter().rect_stroke(
                                    row_rect,
                                    CornerRadius::ZERO,
                                    Stroke::new(1.0, pal::OCHRE),
                                    StrokeKind::Inside,
                                );
                            }

                            let inner_rect = row_rect.shrink2(Vec2::new(8.0, 0.0));
                            let clip = inner_rect.intersect(ui.clip_rect());
                            let mut child_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(inner_rect)
                                    .layout(egui::Layout::left_to_right(Align::Center)),
                            );
                            child_ui.set_clip_rect(clip);
                            child_ui.spacing_mut().item_spacing.x = 8.0;

                            let cb_resp = draw_pixel_checkbox(&mut child_ui, checked);

                            let (badge_fg, badge_bg, badge_txt) = match entry.kind {
                                "struct" => (pal::STEEL, pal::STEEL_BG, "struct"),
                                "union" => (pal::OCHRE, pal::OCHRE_BG, "union "),
                                _ => (pal::SAGE, pal::SAGE_BADGE_BG, "enum  "),
                            };
                            egui::Frame::new()
                                .fill(badge_bg)
                                .stroke(Stroke::new(1.0, badge_fg))
                                .corner_radius(CornerRadius::ZERO)
                                .inner_margin(Margin::symmetric(5, 2))
                                .show(&mut child_ui, |ui| {
                                    ui.label(
                                        RichText::new(badge_txt)
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(badge_fg),
                                    );
                                });

                            let name_resp = child_ui.add(
                                egui::Label::new(
                                    RichText::new(&entry.name)
                                        .font(FontId::new(14.5, FontFamily::Monospace))
                                        .color(pal::TEXT),
                                )
                                .truncate()
                                .sense(Sense::click()),
                            );

                            if entry.name.len() > 26 {
                                name_resp.clone().on_hover_text(&entry.name);
                            }

                            if row_resp.clicked() || cb_resp.clicked() || name_resp.clicked() {
                                toggle_name = Some(entry.name.clone());
                                clicked_row = Some(row);
                            }
                        }
                    });
                    self.dropdown_scroll_y = sa_out.state.clamped_offset().y;

                    if let Some(row) = clicked_row {
                        self.dropdown_active_row = row;
                        self.dropdown_list_focused = true;
                    }
                    if let Some(name) = toggle_name {
                        self.toggle_type(&name);
                    }
                }

                ui.add_space(4.0);
                draw_bevel_divider(ui);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let count_text = if self.type_catalog.is_empty() {
                        format!("{} selected", self.selected_types.len())
                    } else {
                        format!(
                            "{} / {}  ({} selected)",
                            self.filtered_indices.len(),
                            self.type_catalog.len(),
                            self.selected_types.len()
                        )
                    };
                    ui.label(
                        RichText::new(count_text)
                            .font(FontId::new(13.0, FontFamily::Monospace))
                            .color(pal::TEXT_DIM),
                    );
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if pixel_button(
                            ui,
                            "Done",
                            Vec2::new(66.0, 26.0),
                            pal::SAGE_BG,
                            pal::SAGE_HI,
                            pal::SAGE,
                            pal::SAGE_LO,
                            pal::TEXT,
                            true,
                        )
                        .clicked()
                        {
                            close_popup = true;
                        }
                        if pixel_button(
                            ui,
                            "Clear",
                            Vec2::new(66.0, 26.0),
                            pal::BG_SURFACE,
                            pal::BRICK_BG,
                            pal::BEVEL_HI,
                            pal::BEVEL_LO,
                            pal::BRICK,
                            !self.selected_types.is_empty(),
                        )
                        .clicked()
                        {
                            self.clear_selected_types();
                        }
                    });
                });
            });

        if close_popup {
            Popup::close_id(ctx, popup_id);
        }

        if !self.selected_types.is_empty() {
            ui.add_space(5.0);
            let max_w = ui.available_width().max(120.0);
            let chip_font = FontId::new(12.5, FontFamily::Monospace);
            let chip_h = 22.0;
            let gap = 5.0;

            // Pre-group chips into explicit rows bounded strictly by `max_w`
            // so the left panel never expands horizontally regardless of selection count.
            let mut rows: Vec<Vec<(String, f32)>> = vec![Vec::new()];
            let mut cur_x = 0.0f32;
            for name in &self.selected_types {
                let text = format!("{name} ×");
                let text_w = ui
                    .painter()
                    .layout_no_wrap(text, chip_font.clone(), pal::TEXT)
                    .size()
                    .x;
                let chip_w = (text_w + 14.0).min(max_w);
                if cur_x > 0.0 && cur_x + gap + chip_w > max_w {
                    rows.push(Vec::new());
                    cur_x = 0.0;
                }
                if cur_x > 0.0 {
                    cur_x += gap;
                }
                rows.last_mut().unwrap().push((name.clone(), chip_w));
                cur_x += chip_w;
            }

            let mut remove_name: Option<String> = None;
            ScrollArea::vertical()
                .id_salt("selected_chips_scroll")
                .max_height(98.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_max_width(max_w);
                    ui.spacing_mut().item_spacing.y = gap;
                    for row in &rows {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for (name, chip_w) in row {
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(*chip_w, chip_h),
                                    Sense::click(),
                                );
                                let p = ui.painter();
                                let bg = if resp.hovered() {
                                    pal::BRICK_BG
                                } else {
                                    pal::BG_ROW_SEL
                                };
                                let border = if resp.hovered() {
                                    pal::BRICK
                                } else {
                                    pal::SAGE
                                };
                                p.rect_filled(rect, CornerRadius::ZERO, bg);
                                p.rect_stroke(
                                    rect,
                                    CornerRadius::ZERO,
                                    Stroke::new(1.0, border),
                                    StrokeKind::Inside,
                                );
                                let clip = rect.shrink2(Vec2::new(4.0, 0.0)).intersect(ui.clip_rect());
                                let mut chip_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(rect.shrink2(Vec2::new(6.0, 0.0)))
                                        .layout(egui::Layout::left_to_right(Align::Center)),
                                );
                                chip_ui.set_clip_rect(clip);
                                chip_ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{name} ×"))
                                            .font(chip_font.clone())
                                            .color(pal::TEXT),
                                    )
                                    .truncate(),
                                );
                                if resp.on_hover_text(format!("Remove {name}")).clicked() {
                                    remove_name = Some(name.clone());
                                }
                            }
                        });
                    }
                });
            if let Some(name) = remove_name {
                self.toggle_type(&name);
            }
        }
    }

    fn draw_source_tabs(&mut self, ui: &mut egui::Ui) {
        let total = ui.available_width();
        let tab_w = ((total - 8.0) / 3.0).floor();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (mode, label) in [
                (SourceMode::Build, "Build"),
                (SourceMode::LocalPe, "PE image"),
                (SourceMode::LocalPdb, "PDB"),
            ] {
                let active = self.mode == mode;
                let resp = pixel_button(
                    ui,
                    label,
                    Vec2::new(tab_w, 30.0),
                    if active { pal::SAGE_BG } else { pal::BG_SURFACE },
                    if active {
                        pal::SAGE_HI
                    } else {
                        pal::BG_SURFACE_HI
                    },
                    if active { pal::SAGE } else { pal::BEVEL_HI },
                    if active { pal::SAGE_LO } else { pal::BEVEL_LO },
                    if active { pal::TEXT } else { pal::TEXT_DIM },
                    true,
                );
                if resp.clicked() {
                    self.mode = mode;
                }
            }
        });
    }
}

impl eframe::App for QuickHeaderApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        pal::EDITOR_BG.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.ensure_assets(&ctx);
        self.poll_worker(&ctx);

        let generate_shortcut = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));

        egui::Panel::left("controls")
            .resizable(true)
            .default_size(340.0)
            .min_size(290.0)
            .max_size(460.0)
            .frame(
                egui::Frame::new()
                    .fill(pal::BG_PANEL)
                    .stroke(Stroke::new(1.0, pal::INK))
                    .inner_margin(Margin::same(12)),
            )
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                ui.horizontal(|ui| {
                    if let Some(tex) = &self.logo_tex {
                        ui.image((tex.id(), Vec2::splat(44.0)));
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if let Some(tex) = &self.title_tex {
                            let native = tex.resolution_vec2();
                            let scale = if ui.available_width() >= native.x * 4.0 {
                                4.0
                            } else {
                                3.0
                            };
                            ui.image((tex.id(), native * scale));
                        }
                        ui.label(
                            RichText::new("PDB to C header")
                                .size(12.0)
                                .color(pal::TEXT_DIM),
                        );
                    });
                });

                ui.add_space(6.0);
                draw_bevel_divider(ui);
                ui.add_space(6.0);

                ui.label(RichText::new("Source").strong().color(pal::OCHRE).size(14.0));
                self.draw_source_tabs(ui);
                ui.add_space(6.0);

                let mut auto_load = false;
                match self.mode {
                    SourceMode::Build => {
                        ui.label(RichText::new("Windows build").size(13.0).color(pal::TEXT_DIM));
                        ui.add(
                            TextEdit::singleline(&mut self.build)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(8, 6))
                                .hint_text("26100 or 22621.4169"),
                        );
                        ui.add_space(3.0);
                        ui.label(RichText::new("Module").size(13.0).color(pal::TEXT_DIM));
                        ui.add(
                            TextEdit::singleline(&mut self.module)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(8, 6))
                                .hint_text("ntoskrnl.exe, ntdll.dll"),
                        );
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Arch").size(13.0).color(pal::TEXT_DIM));
                            egui::ComboBox::from_id_salt("arch_build")
                                .selected_text(match self.arch {
                                    ArchChoice::Auto => "x64",
                                    other => other.label(),
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.arch, ArchChoice::X64, "x64");
                                    ui.selectable_value(&mut self.arch, ArchChoice::X86, "x86");
                                    ui.selectable_value(&mut self.arch, ArchChoice::Arm64, "arm64");
                                });
                        });
                    }
                    SourceMode::LocalPe => {
                        ui.label(RichText::new("PE file").size(13.0).color(pal::TEXT_DIM));
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.pe_path)
                                    .desired_width(ui.available_width() - 80.0)
                                    .margin(Margin::symmetric(8, 6))
                                    .hint_text("C:\\Windows\\System32\\ntoskrnl.exe"),
                            );
                            if pixel_button(
                                ui,
                                "Open",
                                Vec2::new(70.0, 30.0),
                                pal::BG_SURFACE,
                                pal::BG_SURFACE_HI,
                                pal::BEVEL_HI,
                                pal::BEVEL_LO,
                                pal::TEXT,
                                true,
                            )
                            .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .add_filter("PE binaries", &["exe", "dll", "sys", "efi"])
                                    .add_filter("All files", &["*"])
                                    .pick_file()
                            {
                                self.pe_path = path.display().to_string();
                                self.arch = ArchChoice::Auto;
                                auto_load = true;
                            }
                        });
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Arch").size(13.0).color(pal::TEXT_DIM));
                            egui::ComboBox::from_id_salt("arch_pe")
                                .selected_text(self.arch.label())
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.arch,
                                        ArchChoice::Auto,
                                        "Auto (from PE)",
                                    );
                                    ui.selectable_value(&mut self.arch, ArchChoice::X64, "x64");
                                    ui.selectable_value(&mut self.arch, ArchChoice::X86, "x86");
                                    ui.selectable_value(&mut self.arch, ArchChoice::Arm64, "arm64");
                                });
                        });
                    }
                    SourceMode::LocalPdb => {
                        ui.label(RichText::new("PDB file").size(13.0).color(pal::TEXT_DIM));
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.pdb_path)
                                    .desired_width(ui.available_width() - 80.0)
                                    .margin(Margin::symmetric(8, 6))
                                    .hint_text("ntkrnlmp.pdb"),
                            );
                            if pixel_button(
                                ui,
                                "Open",
                                Vec2::new(70.0, 30.0),
                                pal::BG_SURFACE,
                                pal::BG_SURFACE_HI,
                                pal::BEVEL_HI,
                                pal::BEVEL_LO,
                                pal::TEXT,
                                true,
                            )
                            .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .add_filter("PDB symbols", &["pdb"])
                                    .add_filter("All files", &["*"])
                                    .pick_file()
                            {
                                self.pdb_path = path.display().to_string();
                                auto_load = true;
                            }
                        });
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Arch").size(13.0).color(pal::TEXT_DIM));
                            egui::ComboBox::from_id_salt("arch_pdb")
                                .selected_text(match self.arch {
                                    ArchChoice::Auto => "x64",
                                    other => other.label(),
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.arch, ArchChoice::X64, "x64");
                                    ui.selectable_value(&mut self.arch, ArchChoice::X86, "x86");
                                    ui.selectable_value(&mut self.arch, ArchChoice::Arm64, "arm64");
                                });
                        });
                    }
                }
                if auto_load {
                    self.start_load_types(&ctx);
                }

                ui.add_space(6.0);
                draw_bevel_divider(ui);
                ui.add_space(6.0);

                self.show_type_picker(ui, &ctx);

                ui.add_space(6.0);
                draw_bevel_divider(ui);
                ui.add_space(4.0);

                for (flag, label) in [
                    (&mut self.include_offsets, "Offset comments"),
                    (&mut self.follow_pointers, "Follow pointers"),
                    (&mut self.use_cache, "Use local cache"),
                ] {
                    ui.horizontal(|ui| {
                        let cb = draw_pixel_checkbox(ui, *flag);
                        let lbl = ui.selectable_label(
                            false,
                            RichText::new(label).size(13.5).color(pal::TEXT),
                        );
                        if cb.clicked() || lbl.clicked() {
                            *flag = !*flag;
                        }
                    });
                }

                ui.add_space(4.0);
                ui.collapsing(RichText::new("Editor").size(13.0).color(pal::TEXT_DIM), |ui| {
                    for (flag, label) in [
                        (&mut self.editor_read_only, "Read-only"),
                        (&mut self.show_line_numbers, "Line numbers"),
                        (&mut self.show_indent_guides, "Indent guides"),
                        (&mut self.block_cursor, "Block cursor"),
                    ] {
                        ui.horizontal(|ui| {
                            let cb = draw_pixel_checkbox(ui, *flag);
                            let lbl = ui.selectable_label(
                                false,
                                RichText::new(label).size(13.0).color(pal::TEXT),
                            );
                            if cb.clicked() || lbl.clicked() {
                                *flag = !*flag;
                            }
                        });
                    }
                });

                ui.add_space(4.0);
                ui.collapsing(RichText::new("Advanced").size(13.0).color(pal::TEXT_DIM), |ui| {
                    ui.label(RichText::new("Symbol server").size(12.0).color(pal::TEXT_DIM));
                    ui.add(
                        TextEdit::singleline(&mut self.symbol_server)
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(6, 5)),
                    );
                    ui.add_space(3.0);
                    ui.label(RichText::new("Cache directory").size(12.0).color(pal::TEXT_DIM));
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.cache_dir)
                                .desired_width(ui.available_width() - 78.0)
                                .margin(Margin::symmetric(6, 5)),
                        );
                        if pixel_button(
                            ui,
                            "Dir",
                            Vec2::new(68.0, 28.0),
                            pal::BG_SURFACE,
                            pal::BG_SURFACE_HI,
                            pal::BEVEL_HI,
                            pal::BEVEL_LO,
                            pal::TEXT,
                            true,
                        )
                        .clicked()
                            && let Some(dir) = rfd::FileDialog::new().pick_folder()
                        {
                            self.cache_dir = dir.display().to_string();
                        }
                    });
                });

                ui.add_space(10.0);
                let gen_label = if self.running {
                    "Working..."
                } else {
                    "Generate  (Ctrl+Enter)"
                };
                if (pixel_button(
                    ui,
                    gen_label,
                    Vec2::new(ui.available_width(), 36.0),
                    pal::SAGE_BG,
                    pal::SAGE_HI,
                    pal::SAGE,
                    pal::SAGE_LO,
                    pal::TEXT,
                    !self.running,
                )
                .clicked()
                    || generate_shortcut)
                    && !self.running
                {
                    self.start_generate(&ctx);
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let (led_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                    let led_color = if self.running {
                        let t = ctx.input(|i| i.time);
                        if (t * 5.0) as i64 % 2 == 0 {
                            pal::OCHRE
                        } else {
                            pal::SAGE
                        }
                    } else if self.error.is_some() {
                        pal::BRICK
                    } else {
                        pal::SAGE
                    };
                    ui.painter()
                        .rect_filled(led_rect, CornerRadius::ZERO, led_color);
                    ui.painter().rect_stroke(
                        led_rect,
                        CornerRadius::ZERO,
                        Stroke::new(1.0, pal::INK),
                        StrokeKind::Outside,
                    );
                    ui.label(
                        RichText::new(&self.status)
                            .size(12.5)
                            .color(pal::TEXT_DIM),
                    );
                });

                if !self.loaded_pdb_label.is_empty() {
                    let lbl_resp = ui.add(
                        egui::Label::new(
                            RichText::new(&self.loaded_pdb_label)
                                .size(11.5)
                                .color(pal::TEXT_DIM),
                        )
                        .truncate(),
                    );
                    lbl_resp.on_hover_text(&self.loaded_pdb_label);
                }

                if let Some(err) = &self.error {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(pal::BRICK_BG)
                        .stroke(Stroke::new(1.0, pal::BRICK))
                        .corner_radius(CornerRadius::ZERO)
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(err).color(pal::BRICK).size(12.5));
                        });
                }
            });

        let find_shortcut = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::F));
        let f3_next = ctx.input(|i| !i.modifiers.shift && i.key_pressed(egui::Key::F3));
        let f3_prev = ctx.input(|i| i.modifiers.shift && i.key_pressed(egui::Key::F3));
        if find_shortcut {
            self.focus_find_next_frame = true;
        }

        // Keep search matches index in sync (only recomputed when output or query changes).
        let search_needle = self.search.trim().to_ascii_lowercase();
        if self.search_cache_key.0 != self.output_rev || self.search_cache_key.1 != search_needle {
            self.search_cache_key = (self.output_rev, search_needle.clone());
            self.search_matches = find_all_char_matches(&self.output, &search_needle);
            self.current_match_idx = 0;
            self.cached_galley = None;
            if !self.search_matches.is_empty() {
                self.pending_jump_to_match = true;
            }
        }
        if f3_next && !self.search_matches.is_empty() {
            self.current_match_idx = (self.current_match_idx + 1) % self.search_matches.len();
            self.pending_jump_to_match = true;
            self.cached_galley = None;
        } else if f3_prev && !self.search_matches.is_empty() {
            let len = self.search_matches.len();
            self.current_match_idx = (self.current_match_idx + len - 1) % len;
            self.pending_jump_to_match = true;
            self.cached_galley = None;
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal::EDITOR_BG))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                // VSCode-style top tab bar (34px)
                let tab_h = 34.0;
                let (tab_bar_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), tab_h),
                    Sense::hover(),
                );
                let p = ui.painter();
                p.rect_filled(tab_bar_rect, CornerRadius::ZERO, pal::BG_PANEL);
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(tab_bar_rect.left(), tab_bar_rect.bottom() - 1.0),
                        Vec2::new(tab_bar_rect.width(), 1.0),
                    ),
                    CornerRadius::ZERO,
                    pal::INK,
                );

                let mut tab_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(tab_bar_rect)
                        .layout(egui::Layout::left_to_right(Align::Center)),
                );
                tab_ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);

                // Active file tab
                if !self.output.is_empty() {
                    let tab_label = if self.editor_tab_name.is_empty() {
                        "header.h"
                    } else {
                        &self.editor_tab_name
                    };
                    let dirty_mark = if self.output_dirty { " ●" } else { "" };
                    let tab_text = format!("H  {tab_label}{dirty_mark}");
                    let tab_font = FontId::new(13.0, FontFamily::Monospace);
                    let galley = tab_ui.painter().layout_no_wrap(tab_text, tab_font.clone(), pal::TEXT);
                    let tab_w = (galley.size().x + 28.0).max(120.0);
                    let (t_rect, _) = tab_ui.allocate_exact_size(Vec2::new(tab_w, tab_h), Sense::hover());
                    let tp = tab_ui.painter();
                    tp.rect_filled(t_rect, CornerRadius::ZERO, pal::EDITOR_BG);
                    tp.rect_filled(
                        Rect::from_min_size(t_rect.min, Vec2::new(t_rect.width(), 2.0)),
                        CornerRadius::ZERO,
                        pal::SAGE,
                    );
                    tp.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(t_rect.right() - 1.0, t_rect.top()),
                            Vec2::new(1.0, t_rect.height()),
                        ),
                        CornerRadius::ZERO,
                        pal::INK,
                    );
                    tp.text(
                        Pos2::new(t_rect.left() + 12.0, t_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "H",
                        FontId::new(13.0, FontFamily::Monospace),
                        pal::SYN_TAG,
                    );
                    tp.text(
                        Pos2::new(t_rect.left() + 28.0, t_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{tab_label}{dirty_mark}"),
                        tab_font,
                        if self.output_dirty { pal::OCHRE } else { pal::TEXT },
                    );
                }

                // Right-aligned editor actions + Find box
                tab_ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.0);
                    if pixel_button(
                        ui,
                        "Save as",
                        Vec2::new(74.0, 24.0),
                        pal::BG_SURFACE,
                        pal::BG_SURFACE_HI,
                        pal::BEVEL_HI,
                        pal::BEVEL_LO,
                        pal::TEXT,
                        !self.output.is_empty(),
                    )
                    .clicked()
                    {
                        self.save_output();
                    }
                    let copied = self.copied_until.is_some_and(|t| Instant::now() < t);
                    if pixel_button(
                        ui,
                        if copied { "Copied" } else { "Copy" },
                        Vec2::new(66.0, 24.0),
                        if copied { pal::SAGE_BG } else { pal::BG_SURFACE },
                        pal::BG_SURFACE_HI,
                        if copied { pal::SAGE } else { pal::BEVEL_HI },
                        pal::BEVEL_LO,
                        pal::TEXT,
                        !self.output.is_empty(),
                    )
                    .clicked()
                    {
                        ctx.copy_text(self.output.clone());
                        self.copied_until = Some(Instant::now() + Duration::from_secs(1));
                    }

                    ui.add_space(4.0);
                    let has_matches = !self.search_matches.is_empty();
                    if pixel_button(
                        ui,
                        ">",
                        Vec2::new(24.0, 24.0),
                        pal::BG_SURFACE,
                        pal::BG_SURFACE_HI,
                        pal::BEVEL_HI,
                        pal::BEVEL_LO,
                        pal::TEXT,
                        has_matches,
                    )
                    .clicked()
                    {
                        self.current_match_idx = (self.current_match_idx + 1) % self.search_matches.len();
                        self.pending_jump_to_match = true;
                        self.cached_galley = None;
                    }
                    if pixel_button(
                        ui,
                        "<",
                        Vec2::new(24.0, 24.0),
                        pal::BG_SURFACE,
                        pal::BG_SURFACE_HI,
                        pal::BEVEL_HI,
                        pal::BEVEL_LO,
                        pal::TEXT,
                        has_matches,
                    )
                    .clicked()
                    {
                        let len = self.search_matches.len();
                        self.current_match_idx = (self.current_match_idx + len - 1) % len;
                        self.pending_jump_to_match = true;
                        self.cached_galley = None;
                    }

                    if !search_needle.is_empty() && !self.output.is_empty() {
                        let txt = if has_matches {
                            format!("{}/{}", self.current_match_idx + 1, self.search_matches.len())
                        } else {
                            "0/0".to_string()
                        };
                        ui.label(
                            RichText::new(txt)
                                .size(12.0)
                                .color(if has_matches { pal::OCHRE } else { pal::BRICK }),
                        );
                    }

                    let mut clear_search = false;
                    if !self.search.is_empty()
                        && pixel_button(
                            ui,
                            "×",
                            Vec2::new(24.0, 24.0),
                            pal::BG_SURFACE,
                            pal::BRICK_BG,
                            pal::BEVEL_HI,
                            pal::BEVEL_LO,
                            pal::BRICK,
                            true,
                        )
                        .on_hover_text("Clear search (Esc)")
                        .clicked()
                    {
                        clear_search = true;
                    }

                    let find_resp = ui.add(
                        TextEdit::singleline(&mut self.search)
                            .id_salt("editor_find_box")
                            .desired_width(165.0)
                            .margin(Margin::symmetric(7, 3))
                            .font(FontId::new(13.0, FontFamily::Monospace))
                            .hint_text("Find (Ctrl+F)"),
                    );
                    if self.focus_find_next_frame {
                        find_resp.request_focus();
                        self.focus_find_next_frame = false;
                    }
                    let esc_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                    if esc_pressed
                        && (find_resp.has_focus()
                            || (!Popup::is_any_open(&ctx) && !self.search.is_empty()))
                    {
                        clear_search = true;
                        find_resp.surrender_focus();
                    } else if find_resp.lost_focus()
                        && ctx.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        if has_matches {
                            let shift = ctx.input(|i| i.modifiers.shift);
                            let len = self.search_matches.len();
                            self.current_match_idx = if shift {
                                (self.current_match_idx + len - 1) % len
                            } else {
                                (self.current_match_idx + 1) % len
                            };
                            self.pending_jump_to_match = true;
                            self.cached_galley = None;
                        }
                        find_resp.request_focus();
                    }

                    if clear_search {
                        self.search.clear();
                        self.search_cache_key = (self.output_rev, String::new());
                        self.search_matches.clear();
                        self.current_match_idx = 0;
                        self.pending_jump_to_match = false;
                        self.cached_galley = None;
                        find_resp.surrender_focus();
                    }
                });

                // Main editor viewport fills EXACT space between tab bar and status bar
                let status_h = 24.0;
                let editor_h = (ui.available_height() - status_h).max(60.0);
                let editor_w = ui.available_width();
                let (body_rect, _) = ui.allocate_exact_size(Vec2::new(editor_w, editor_h), Sense::hover());

                if self.output.is_empty() {
                    let mut empty_ui = ui.new_child(egui::UiBuilder::new().max_rect(body_rect));
                    empty_ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space((editor_h * 0.28).max(16.0));
                            if let Some(tex) = &self.empty_tex {
                                ui.image((tex.id(), Vec2::splat(96.0)));
                            }
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("Select a source and click Generate.")
                                    .size(14.5)
                                    .color(pal::TEXT_DIM),
                            );
                        });
                    });
                } else {
                    let font_id = FontId::new(14.5, FontFamily::Monospace);
                    let char_w = ui
                        .painter()
                        .layout_no_wrap("0".to_string(), font_id.clone(), pal::TEXT)
                        .size()
                        .x
                        .max(7.0);
                    let total_lines = self.output_line_starts.len().max(1);
                    let digits = total_lines.to_string().len().max(3);
                    let gutter_w = if self.show_line_numbers {
                        (digits as f32) * 9.0 + 24.0
                    } else {
                        0.0
                    };
                    let editor_pad_x = 12.0;

                    let mut editor_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(body_rect)
                            .layout(egui::Layout::top_down(Align::Min)),
                    );
                    editor_ui.set_clip_rect(body_rect);
                    editor_ui.spacing_mut().item_spacing = Vec2::ZERO;

                    let mut new_cursor_pos: Option<(usize, usize)> = None;
                    let mut text_changed = false;

                    ScrollArea::vertical()
                        .id_salt("editor_vscroll")
                        .auto_shrink([false, false])
                        .show(&mut editor_ui, |ui| {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::ZERO;

                                // Left line-number gutter (zero width when disabled)
                                let gutter_left = ui.cursor().left();
                                let gutter_top = ui.cursor().top();
                                let gutter_min_h = editor_h;
                                let gutter_rect = if self.show_line_numbers {
                                    ui.allocate_exact_size(
                                        Vec2::new(gutter_w, gutter_min_h),
                                        Sense::hover(),
                                    )
                                    .0
                                } else {
                                    Rect::from_min_size(Pos2::new(gutter_left, gutter_top), Vec2::ZERO)
                                };

                                // Right horizontally-scrollable code surface
                                let code_avail_w = (editor_w - gutter_w - 14.0).max(120.0);
                                let out_rev = self.output_rev;
                                let active_match_range = self
                                    .search_matches
                                    .get(self.current_match_idx)
                                    .copied();
                                let active_match_idx = self.current_match_idx;
                                let search_q = search_needle.clone();
                                let cached_galley = &mut self.cached_galley;
                                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap_width: f32| {
                                    let text = buf.as_str();
                                    if let Some((rev, q, mi, g)) = cached_galley.as_ref()
                                        && *rev == out_rev
                                        && *q == search_q
                                        && *mi == active_match_idx
                                    {
                                        return Arc::clone(g);
                                    }
                                    let job = build_c_editor_job(text, &font_id, &search_q, active_match_range);
                                    let galley = ui.painter().layout_job(job);
                                    *cached_galley = Some((out_rev, search_q.clone(), active_match_idx, Arc::clone(&galley)));
                                    galley
                                };

                                let editor_id = ui.scope_id().with("code_editor");
                                let jump_target = if self.pending_jump_to_match {
                                    active_match_range
                                } else {
                                    None
                                };
                                let read_only = self.editor_read_only;
                                let block_cursor = self.block_cursor;
                                let show_indent_guides = self.show_indent_guides;
                                let show_line_numbers = self.show_line_numbers;
                                let indent_levels = &self.output_indent_levels;
                                let line_starts = &self.output_line_starts;

                                // Apply jump cursor range BEFORE TextEdit renders so selection updates cleanly
                                if let Some((ms, me)) = jump_target {
                                    let mut state = egui::text_edit::TextEditState::load(ui.ctx(), editor_id)
                                        .unwrap_or_default();
                                    let c1 = egui::text::CCursor::new(ms);
                                    let c2 = egui::text::CCursor::new(me);
                                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(c1, c2)));
                                    state.store(ui.ctx(), editor_id);
                                }

                                let mut pending_v_scroll: Option<Rect> = None;

                                let h_out = ScrollArea::horizontal()
                                    .id_salt("editor_hscroll")
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        let prev_cursor_color = ui.visuals().text_cursor.stroke.color;
                                        if block_cursor {
                                            ui.visuals_mut().text_cursor.stroke.color = Color32::TRANSPARENT;
                                        }

                                        let edit_out = if read_only {
                                            let mut ro_text = self.output.as_str();
                                            TextEdit::multiline(&mut ro_text)
                                                .id(editor_id)
                                                .code_editor()
                                                .frame(egui::Frame::NONE)
                                                .background_color(pal::EDITOR_BG)
                                                .margin(Margin::symmetric(editor_pad_x as i8, 8))
                                                .desired_width(code_avail_w)
                                                .desired_rows(1)
                                                .min_size(Vec2::new(code_avail_w, editor_h))
                                                .layouter(&mut layouter)
                                                .show(ui)
                                        } else {
                                            TextEdit::multiline(&mut self.output)
                                                .id(editor_id)
                                                .code_editor()
                                                .frame(egui::Frame::NONE)
                                                .background_color(pal::EDITOR_BG)
                                                .margin(Margin::symmetric(editor_pad_x as i8, 8))
                                                .desired_width(code_avail_w)
                                                .desired_rows(1)
                                                .min_size(Vec2::new(code_avail_w, editor_h))
                                                .layouter(&mut layouter)
                                                .show(ui)
                                        };

                                        if block_cursor {
                                            ui.visuals_mut().text_cursor.stroke.color = prev_cursor_color;
                                        }

                                        // Compute active line/col from cursor
                                        let active_line_0 = edit_out.cursor_range.map(|cr| {
                                            let (ln, col) = char_idx_to_line_col(line_starts, cr.primary.index.into());
                                            new_cursor_pos = Some((ln + 1, col + 1));
                                            ln
                                        });

                                        // Scroll to active search match:
                                        // - Horizontal scroll target goes to THIS inner hscroll `ui`
                                        // - Vertical scroll target MUST go to the OUTER vscroll `ui`
                                        //   (inner ScrollArea swallows both axes of scroll_target!)
                                        if let Some((ms, me)) = jump_target {
                                            let m_start = edit_out.galley.pos_from_cursor(egui::text::CCursor::new(ms));
                                            let m_end = edit_out.galley.pos_from_cursor(egui::text::CCursor::new(me));
                                            let y_min = (edit_out.galley_pos.y + m_start.min.y).min(edit_out.galley_pos.y + m_end.min.y);
                                            let y_max = (edit_out.galley_pos.y + m_start.max.y).max(edit_out.galley_pos.y + m_end.max.y);
                                            let x_min = (edit_out.galley_pos.x + m_start.min.x).min(edit_out.galley_pos.x + m_end.min.x);
                                            let x_max = (edit_out.galley_pos.x + m_start.max.x).max(edit_out.galley_pos.x + m_end.max.x);
                                            let h_rect = Rect::from_min_max(
                                                Pos2::new(x_min - 32.0, y_min),
                                                Pos2::new(x_max + 32.0, y_max),
                                            );
                                            ui.scroll_to_rect(h_rect, Some(Align::Center));
                                            pending_v_scroll = Some(Rect::from_min_max(
                                                Pos2::new(gutter_left, y_min - 24.0),
                                                Pos2::new(gutter_left + 10.0, y_max + 24.0),
                                            ));
                                        }

                                        // Paint vertical indent guide lines (VSCode style)
                                        if show_indent_guides {
                                            let active_depth = active_line_0
                                                .and_then(|ln| indent_levels.get(ln).copied())
                                                .unwrap_or(0);
                                            let guide_clip = ui.clip_rect().intersect(body_rect);
                                            let ep = ui.painter().with_clip_rect(guide_clip);
                                            let gx0 = edit_out.galley_pos.x;
                                            let oy = edit_out.galley_pos.y;
                                            let step = char_w * 4.0;
                                            let mut lline = 0usize;
                                            let mut first_row = true;
                                            for placed in &edit_out.galley.rows {
                                                let ry = oy + placed.pos.y;
                                                let rh = placed.rect().height().max(16.0);
                                                if first_row && ry + rh >= guide_clip.top() && ry <= guide_clip.bottom() {
                                                    let depth = indent_levels.get(lline).copied().unwrap_or(0);
                                                    for d in 0..depth {
                                                        let x = (gx0 + d as f32 * step).floor() + 0.5;
                                                        let is_act = active_depth > 0 && d + 1 == active_depth;
                                                        let col = if is_act {
                                                            pal::EDITOR_GUIDE_ACT
                                                        } else {
                                                            pal::EDITOR_GUIDE
                                                        };
                                                        ep.rect_filled(
                                                            Rect::from_min_size(Pos2::new(x, ry), Vec2::new(1.0, rh)),
                                                            CornerRadius::ZERO,
                                                            col,
                                                        );
                                                    }
                                                }
                                                first_row = placed.ends_with_newline;
                                                if placed.ends_with_newline {
                                                    lline += 1;
                                                }
                                            }
                                        }

                                        // Paint block cursor when enabled and editor has focus
                                        if block_cursor
                                            && edit_out.response.has_focus()
                                            && let Some(cr) = edit_out.cursor_range
                                        {
                                            let c_rect = edit_out.galley.pos_from_cursor(cr.primary);
                                            let b_rect = Rect::from_min_size(
                                                edit_out.galley_pos + c_rect.min.to_vec2(),
                                                Vec2::new(char_w.max(8.0), c_rect.height().max(16.0)),
                                            );
                                            let bp = ui.painter().with_clip_rect(ui.clip_rect().intersect(body_rect));
                                            bp.rect_filled(
                                                b_rect,
                                                CornerRadius::ZERO,
                                                Color32::from_rgba_unmultiplied(0xe6, 0xe1, 0xd3, 120),
                                            );
                                            bp.rect_stroke(
                                                b_rect,
                                                CornerRadius::ZERO,
                                                Stroke::new(1.0, pal::TEXT),
                                                StrokeKind::Inside,
                                            );
                                        }

                                        (edit_out, active_line_0)
                                    });

                                let (edit_out, active_line_0) = h_out.inner;
                                if let Some(v_rect) = pending_v_scroll {
                                    ui.scroll_to_rect(v_rect, Some(Align::Center));
                                }
                                if !read_only && edit_out.response.changed() {
                                    text_changed = true;
                                }
                                if jump_target.is_some() {
                                    self.pending_jump_to_match = false;
                                }

                                if show_line_numbers {
                                    let full_h = (edit_out.galley.size().y + 24.0).max(gutter_min_h);
                                    let full_gutter_rect = Rect::from_min_size(
                                        Pos2::new(gutter_left, gutter_top),
                                        Vec2::new(gutter_w, full_h),
                                    );
                                    if full_h > gutter_rect.height() {
                                        let _ = ui.allocate_rect(full_gutter_rect, Sense::hover());
                                    }

                                    let gp = ui.painter().with_clip_rect(
                                        full_gutter_rect.intersect(body_rect),
                                    );
                                    gp.rect_filled(full_gutter_rect, CornerRadius::ZERO, pal::EDITOR_GUTTER);
                                    gp.rect_filled(
                                        Rect::from_min_size(
                                            Pos2::new(full_gutter_rect.right() - 1.0, full_gutter_rect.top()),
                                            Vec2::new(1.0, full_gutter_rect.height()),
                                        ),
                                        CornerRadius::ZERO,
                                        pal::EDITOR_GUTTER_BORDER,
                                    );

                                    let clip_top = body_rect.top();
                                    let clip_bot = body_rect.bottom();
                                    let origin_y = edit_out.galley_pos.y;
                                    let mut logical_line = 0usize;
                                    let mut first_row_of_line = true;

                                    for placed in &edit_out.galley.rows {
                                        let row_y = origin_y + placed.pos.y;
                                        let row_h = placed.rect().height().max(16.0);
                                        if first_row_of_line && row_y + row_h >= clip_top && row_y <= clip_bot {
                                            let is_act = active_line_0 == Some(logical_line);
                                            if is_act {
                                                gp.rect_filled(
                                                    Rect::from_min_size(
                                                        Pos2::new(full_gutter_rect.left(), row_y),
                                                        Vec2::new(full_gutter_rect.width() - 1.0, row_h),
                                                    ),
                                                    CornerRadius::ZERO,
                                                    pal::EDITOR_LINE_HI,
                                                );
                                            }
                                            gp.text(
                                                Pos2::new(full_gutter_rect.right() - 10.0, row_y + row_h * 0.5),
                                                egui::Align2::RIGHT_CENTER,
                                                (logical_line + 1).to_string(),
                                                FontId::new(13.0, FontFamily::Monospace),
                                                if is_act {
                                                    pal::EDITOR_LINENO_ACT
                                                } else {
                                                    pal::EDITOR_LINENO
                                                },
                                            );
                                        }
                                        first_row_of_line = placed.ends_with_newline;
                                        if placed.ends_with_newline {
                                            logical_line += 1;
                                        }
                                    }
                                }
                            });
                        });

                    if text_changed {
                        self.output_dirty = true;
                        self.output_rev = self.output_rev.wrapping_add(1);
                        self.output_line_starts = compute_line_starts(&self.output);
                        self.output_indent_levels = compute_indent_levels(&self.output);
                        self.cached_galley = None;
                    }
                    if let Some((ln, col)) = new_cursor_pos {
                        self.editor_cursor_line = ln;
                        self.editor_cursor_col = col;
                    }
                }

                // VSCode-style bottom status bar (24px)
                let (sb_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), status_h),
                    Sense::hover(),
                );
                let sp = ui.painter();
                sp.rect_filled(sb_rect, CornerRadius::ZERO, pal::BG_PANEL);
                sp.rect_filled(
                    Rect::from_min_size(sb_rect.min, Vec2::new(sb_rect.width(), 1.0)),
                    CornerRadius::ZERO,
                    pal::EDITOR_GUTTER_BORDER,
                );

                let mut sb_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(sb_rect.shrink2(Vec2::new(10.0, 0.0)))
                        .layout(egui::Layout::left_to_right(Align::Center)),
                );
                sb_ui.spacing_mut().item_spacing.x = 12.0;
                if !self.output.is_empty() {
                    sb_ui.label(
                        RichText::new(format!(
                            "Ln {}, Col {}",
                            self.editor_cursor_line, self.editor_cursor_col
                        ))
                        .size(12.0)
                        .color(pal::TEXT_DIM),
                    );
                    if sb_ui
                        .selectable_label(
                            false,
                            RichText::new(if self.editor_read_only { "RO" } else { "EDIT" })
                                .size(12.0)
                                .color(if self.editor_read_only {
                                    pal::STEEL
                                } else {
                                    pal::OCHRE
                                }),
                        )
                        .on_hover_text("Toggle read-only")
                        .clicked()
                    {
                        self.editor_read_only = !self.editor_read_only;
                    }
                    if sb_ui
                        .selectable_label(
                            false,
                            RichText::new(if self.block_cursor { "BLOCK" } else { "BAR" })
                                .size(12.0)
                                .color(pal::TEXT_DIM),
                        )
                        .on_hover_text("Toggle cursor shape")
                        .clicked()
                    {
                        self.block_cursor = !self.block_cursor;
                    }
                    sb_ui.label(RichText::new("UTF-8").size(12.0).color(pal::TEXT_DIM));
                    sb_ui.label(RichText::new("LF").size(12.0).color(pal::TEXT_DIM));
                    sb_ui.label(RichText::new("C Header").size(12.0).color(pal::STEEL));
                    if self.output_dirty {
                        sb_ui.label(RichText::new("Modified").size(12.0).color(pal::OCHRE));
                    }
                } else {
                    sb_ui.label(RichText::new("Ready").size(12.0).color(pal::TEXT_DIM));
                }
                if !self.summary.is_empty() {
                    sb_ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.summary)
                                    .size(12.0)
                                    .color(pal::TEXT_DIM),
                            )
                            .truncate(),
                        );
                    });
                }
            });
    }
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (i, ch) in text.chars().enumerate() {
        if ch == '\n' {
            starts.push(i + 1);
        }
    }
    starts
}

fn compute_indent_levels(text: &str) -> Vec<u16> {
    let mut levels = Vec::new();
    let mut depth: u16 = 0;
    for line in text.split('\n') {
        let trimmed = line.trim_start();
        let leading_close = trimmed.starts_with('}');
        let line_depth = if leading_close {
            depth.saturating_sub(1)
        } else {
            depth
        };
        levels.push(line_depth);
        if !trimmed.starts_with("//") {
            let code = trimmed.split("/*").next().unwrap_or(trimmed);
            for b in code.bytes() {
                if b == b'{' {
                    depth = depth.saturating_add(1);
                } else if b == b'}' {
                    depth = depth.saturating_sub(1);
                }
            }
        }
    }
    levels
}

fn find_all_char_matches(text: &str, needle_lower: &str) -> Vec<(usize, usize)> {
    if needle_lower.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let needle_len = needle_lower.chars().count();
    let mut matches = Vec::new();
    if text.is_ascii() {
        let lower = text.to_ascii_lowercase();
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(needle_lower) {
            let start = from + rel;
            matches.push((start, start + needle_len));
            from = start + needle_lower.len().max(1);
        }
    } else {
        let lower = text.to_lowercase();
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(needle_lower) {
            let b_start = from + rel;
            let c_start = lower[..b_start].chars().count();
            matches.push((c_start, c_start + needle_len));
            from = b_start + needle_lower.len().max(1);
        }
    }
    matches
}

fn char_idx_to_line_col(line_starts: &[usize], char_idx: usize) -> (usize, usize) {
    let line = match line_starts.binary_search(&char_idx) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    };
    let col = char_idx.saturating_sub(line_starts.get(line).copied().unwrap_or(0));
    (line, col)
}

fn build_c_editor_job(
    text: &str,
    font: &FontId,
    needle_lower: &str,
    active_match: Option<(usize, usize)>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut line_char_start = 0usize;

    for (line_idx, line) in text.split('\n').enumerate() {
        if line_idx > 0 {
            job.append("\n", 0.0, egui::TextFormat::simple(font.clone(), pal::SYN_TEXT));
            line_char_start += 1;
        }
        append_highlighted_line(&mut job, line, line_char_start, font, needle_lower, active_match);
        line_char_start += line.chars().count();
    }

    job
}

fn append_highlighted_line(
    job: &mut LayoutJob,
    line: &str,
    line_char_start: usize,
    font: &FontId,
    needle_lower: &str,
    active_match: Option<(usize, usize)>,
) {
    let mut hit_ranges: Vec<(usize, usize, bool)> = Vec::new();
    if !needle_lower.is_empty() && line.is_ascii() {
        let lower = line.to_ascii_lowercase();
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(needle_lower) {
            let start = from + rel;
            let end = start + needle_lower.len();
            let is_active = active_match == Some((line_char_start + start, line_char_start + end));
            hit_ranges.push((start, end, is_active));
            from = end;
        }
    }

    let push_span = |job: &mut LayoutJob, base_offset: usize, slice: &str, color: Color32| {
        if hit_ranges.is_empty() {
            job.append(slice, 0.0, egui::TextFormat::simple(font.clone(), color));
            return;
        }
        let span_end = base_offset + slice.len();
        let mut cur = base_offset;
        for &(hs, he, is_active) in &hit_ranges {
            if he <= cur {
                continue;
            }
            if hs >= span_end {
                break;
            }
            if hs > cur {
                let s = &slice[(cur - base_offset)..(hs - base_offset)];
                job.append(s, 0.0, egui::TextFormat::simple(font.clone(), color));
            }
            let os = hs.max(cur);
            let oe = he.min(span_end);
            let mut fmt = egui::TextFormat::simple(
                font.clone(),
                if is_active {
                    Color32::from_rgb(0x14, 0x14, 0x14)
                } else {
                    Color32::from_rgb(0xf0, 0xe8, 0xd4)
                },
            );
            fmt.background = if is_active {
                pal::EDITOR_FIND_ACT
            } else {
                pal::EDITOR_FIND_BG
            };
            job.append(&slice[(os - base_offset)..(oe - base_offset)], 0.0, fmt);
            cur = oe;
        }
        if cur < span_end {
            job.append(
                &slice[(cur - base_offset)..],
                0.0,
                egui::TextFormat::simple(font.clone(), color),
            );
        }
    };

    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        push_span(job, 0, line, pal::SYN_COMMENT);
        return;
    }
    if trimmed.starts_with('#') {
        push_span(job, 0, line, pal::SYN_PREPROC);
        return;
    }

    let (code, comment_off) = if let Some(idx) = line.find("/*") {
        (&line[..idx], Some(idx))
    } else {
        (line, None)
    };

    let mut pos = 0;
    let mut prev_was_tag_kw = false;
    let bytes = code.as_bytes();
    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = pos;
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
            {
                pos += 1;
            }
            let word = &code[start..pos];
            let color = if is_kw(word) {
                prev_was_tag_kw = matches!(word, "struct" | "union" | "enum");
                pal::SYN_KW
            } else if is_primitive(word) {
                prev_was_tag_kw = false;
                pal::SYN_TYPE
            } else if prev_was_tag_kw {
                prev_was_tag_kw = false;
                pal::SYN_TAG
            } else {
                pal::SYN_TEXT
            };
            push_span(job, start, word, color);
        } else if b.is_ascii_digit() {
            prev_was_tag_kw = false;
            let start = pos;
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_hexdigit() || bytes[pos] == b'x' || bytes[pos] == b'X')
            {
                pos += 1;
            }
            push_span(job, start, &code[start..pos], pal::SYN_NUM);
        } else {
            if !b.is_ascii_whitespace() {
                prev_was_tag_kw = false;
            }
            let start = pos;
            pos += 1;
            while pos < bytes.len()
                && !(bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
            {
                pos += 1;
            }
            push_span(job, start, &code[start..pos], pal::SYN_TEXT);
        }
    }

    if let Some(c_off) = comment_off {
        push_span(job, c_off, &line[c_off..], pal::SYN_COMMENT);
    }
}

fn is_kw(word: &str) -> bool {
    matches!(
        word,
        "struct" | "union" | "enum" | "typedef" | "const" | "volatile"
    )
}

fn is_primitive(word: &str) -> bool {
    matches!(
        word,
        "unsigned"
            | "signed"
            | "void"
            | "char"
            | "short"
            | "int"
            | "long"
            | "float"
            | "double"
            | "__int8"
            | "__int16"
            | "__int32"
            | "__int64"
    )
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("QuickHeader")
            .with_icon(make_window_icon())
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([820.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "QuickHeader",
        options,
        Box::new(|_cc| Ok(Box::new(QuickHeaderApp::default()))),
    )
}
