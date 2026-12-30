#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, FontFamily, FontId, IconData, Margin, Popup,
    PopupCloseBehavior, Pos2, Rect, RichText, ScrollArea, Sense, Shadow, Stroke, StrokeKind,
    TextEdit, TextStyle, TextureHandle, TextureOptions, Vec2, text::LayoutJob,
};
use quickhdr::cache;
use quickhdr::symserver::DEFAULT_SYMBOL_SERVER;
use quickhdr::winbindex::Arch;
use quickhdr::{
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

// --- Midnight Cartridge pixel-art palette ---
mod pal {
    use eframe::egui::Color32;

    pub const BG_DEEP: Color32 = Color32::from_rgb(0x11, 0x0f, 0x1d);
    pub const BG_PANEL: Color32 = Color32::from_rgb(0x1a, 0x18, 0x2e);
    pub const BG_SURFACE: Color32 = Color32::from_rgb(0x26, 0x23, 0x45);
    pub const BG_SURFACE_HI: Color32 = Color32::from_rgb(0x34, 0x30, 0x5c);
    pub const BG_INPUT: Color32 = Color32::from_rgb(0x0c, 0x0a, 0x16);
    pub const BG_ROW_ALT: Color32 = Color32::from_rgb(0x16, 0x14, 0x26);
    pub const BG_ROW_SEL: Color32 = Color32::from_rgb(0x1d, 0x3b, 0x44);

    pub const INK: Color32 = Color32::from_rgb(0x06, 0x05, 0x0c);
    pub const BORDER: Color32 = Color32::from_rgb(0x4a, 0x44, 0x78);
    pub const BORDER_HI: Color32 = Color32::from_rgb(0x74, 0x6c, 0xb0);
    pub const BORDER_LO: Color32 = Color32::from_rgb(0x13, 0x11, 0x22);

    pub const TEXT: Color32 = Color32::from_rgb(0xf4, 0xed, 0xd8);
    pub const TEXT_DIM: Color32 = Color32::from_rgb(0x9b, 0x94, 0xc2);

    pub const CYAN: Color32 = Color32::from_rgb(0x5c, 0xf2, 0xd6);
    pub const TEAL: Color32 = Color32::from_rgb(0x24, 0x8a, 0x79);
    pub const TEAL_HI: Color32 = Color32::from_rgb(0x2f, 0xa8, 0x93);
    pub const TEAL_DARK: Color32 = Color32::from_rgb(0x11, 0x4a, 0x42);

    pub const SKY: Color32 = Color32::from_rgb(0x68, 0xd4, 0xff);
    pub const SKY_BG: Color32 = Color32::from_rgb(0x15, 0x30, 0x46);
    pub const AMBER: Color32 = Color32::from_rgb(0xff, 0xc2, 0x52);
    pub const AMBER_BG: Color32 = Color32::from_rgb(0x3a, 0x29, 0x12);
    pub const MINT: Color32 = Color32::from_rgb(0x7e, 0xf2, 0x91);
    pub const MINT_BG: Color32 = Color32::from_rgb(0x15, 0x36, 0x20);
    pub const PINK: Color32 = Color32::from_rgb(0xff, 0x79, 0xb0);
    pub const COMMENT: Color32 = Color32::from_rgb(0x7c, 0x86, 0xa8);

    pub const RED: Color32 = Color32::from_rgb(0xff, 0x5d, 0x73);
    pub const RED_BG: Color32 = Color32::from_rgb(0x3a, 0x14, 0x20);
}

// 16x16 pixel-art microchip/header icon
const LOGO_SPRITE: [&str; 16] = [
    "....g..g..g..g..",
    "...iiiiiiiiiiii.",
    "..issssssssssssi",
    "..isccccccccccsi",
    ".giscc......ccsi",
    "..iscc.cccc.ccsi",
    "..iscc.c..c.ccsi",
    ".giscc.cccc.ccsi",
    "..iscc.c..c.ccsi",
    "..iscc.c..c.ccsi",
    ".giscc......ccsi",
    "..iscc.aaaa.ccsi",
    "..isccccccccccsi",
    "..iddddddddddddi",
    "...iiiiiiiiiiii.",
    "....g..g..g..g..",
];

// 20x20 pixel-art retro floppy/header empty-state sprite
const EMPTY_SPRITE: [&str; 20] = [
    "....a...............",
    "...aaa..iiiiiiiiii..",
    "....a..issssssssssi.",
    "......issssssssssssi",
    "..c..isssmmmmmmmmssi",
    ".....issmssssssssmsi",
    ".....issmssssccssmsi",
    ".....issmsssccccsmsi",
    ".....issmssssccssmsi",
    ".....issmssssssssmsi",
    ".....isssmmmmmmmmssi",
    ".....isssssssssssssi",
    ".....isddssssssddssi",
    ".....isdwwwwwwwwdssi",
    ".....isdw..ww..wdssi",
    ".....isdw......wdssi",
    ".....isdw..ww..wdssi",
    ".....isdwwwwwwwwdssi",
    "......iddddddddddi..",
    ".......iiiiiiiiii...",
];

fn sprite_color(ch: char) -> Color32 {
    match ch {
        'i' => pal::INK,
        's' => pal::BG_SURFACE_HI,
        'd' => pal::BG_SURFACE,
        'c' => pal::CYAN,
        'm' => pal::TEAL,
        'a' => pal::AMBER,
        'g' => pal::AMBER,
        'w' => pal::TEXT,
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
    style.spacing.window_margin = Margin::same(12);
    style.spacing.menu_margin = Margin::same(10);
    style.spacing.scroll.bar_width = 10.0;
    style.spacing.scroll.bar_inner_margin = 2.0;

    // Larger, super crisp monospace-forward typography
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(22.0, FontFamily::Monospace),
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
    v.window_stroke = Stroke::new(2.0, pal::BORDER_HI);
    v.window_shadow = Shadow {
        offset: [4, 4],
        blur: 0,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(0, 0, 0, 180),
    };
    v.popup_shadow = Shadow {
        offset: [4, 4],
        blur: 0,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(0, 0, 0, 210),
    };

    v.selection.bg_fill = pal::TEAL;
    v.selection.stroke = Stroke::new(1.0, pal::CYAN);
    v.hyperlink_color = pal::CYAN;
    v.warn_fg_color = pal::AMBER;
    v.error_fg_color = pal::RED;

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
        Stroke::new(2.0, pal::BORDER),
        pal::TEXT,
    );
    set_widget(
        &mut v.widgets.hovered,
        pal::BG_SURFACE_HI,
        Stroke::new(2.0, pal::CYAN),
        pal::TEXT,
    );
    set_widget(
        &mut v.widgets.active,
        pal::TEAL,
        Stroke::new(2.0, pal::CYAN),
        pal::TEXT,
    );
    set_widget(
        &mut v.widgets.open,
        pal::BG_SURFACE_HI,
        Stroke::new(2.0, pal::CYAN),
        pal::CYAN,
    );

    style.visuals = v;
    ctx.set_style_of(egui::Theme::Dark, style);
}

/// Draws a chunky 16-bit checkerboard divider bar.
fn draw_pixel_divider(ui: &mut egui::Ui, c1: Color32, c2: Color32) {
    let width = ui.available_width().max(4.0);
    let cell = 4.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, cell * 2.0), Sense::hover());
    let painter = ui.painter();
    let cols = (width / cell).ceil() as usize;
    for col in 0..cols {
        let x = rect.left() + col as f32 * cell;
        let w = cell.min(rect.right() - x);
        let top_c = if col % 2 == 0 { c1 } else { c2 };
        let bot_c = if col % 2 == 0 { c2 } else { c1 };
        painter.rect_filled(Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(w, cell)), CornerRadius::ZERO, top_c);
        painter.rect_filled(Rect::from_min_size(Pos2::new(x, rect.top() + cell), Vec2::new(w, cell)), CornerRadius::ZERO, bot_c);
    }
}

/// Chunky beveled pixel button with hard 2px drop shadow.
fn pixel_button(
    ui: &mut egui::Ui,
    label: &str,
    size: Vec2,
    fill: Color32,
    fill_hover: Color32,
    border_hi: Color32,
    border_lo: Color32,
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
    let shift = if pressed { Vec2::new(1.0, 1.0) } else { Vec2::ZERO };

    // Hard drop shadow
    if enabled && !pressed {
        let shadow_rect = Rect::from_min_size(rect.min + Vec2::new(2.0, 2.0), rect.size() - Vec2::new(2.0, 2.0));
        painter.rect_filled(shadow_rect, CornerRadius::ZERO, pal::INK);
    }

    let body = Rect::from_min_size(rect.min + shift, rect.size() - Vec2::new(2.0, 2.0));
    let bg = if !enabled {
        pal::BG_ROW_ALT
    } else if hovered {
        fill_hover
    } else {
        fill
    };
    let fg = if enabled { text_color } else { pal::TEXT_DIM };
    let hi = if enabled { border_hi } else { pal::BORDER };
    let lo = if enabled { border_lo } else { pal::BORDER_LO };

    painter.rect_filled(body, CornerRadius::ZERO, bg);
    // Top & left highlight bevel
    painter.rect_filled(
        Rect::from_min_max(body.min, Pos2::new(body.right(), body.top() + 2.0)),
        CornerRadius::ZERO,
        hi,
    );
    painter.rect_filled(
        Rect::from_min_max(body.min, Pos2::new(body.left() + 2.0, body.bottom())),
        CornerRadius::ZERO,
        hi,
    );
    // Bottom & right shadow bevel
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(body.left(), body.bottom() - 2.0), body.max),
        CornerRadius::ZERO,
        lo,
    );
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(body.right() - 2.0, body.top()), body.max),
        CornerRadius::ZERO,
        lo,
    );
    // Outer ink frame
    painter.rect_stroke(body, CornerRadius::ZERO, Stroke::new(1.0, pal::INK), StrokeKind::Outside);

    let font = FontId::new(14.0, FontFamily::Monospace);
    painter.text(
        body.center() + Vec2::new(1.0, 1.0),
        egui::Align2::CENTER_CENTER,
        label,
        font.clone(),
        Color32::from_rgba_unmultiplied(0, 0, 0, 150),
    );
    painter.text(body.center(), egui::Align2::CENTER_CENTER, label, font, fg);
    resp
}

/// Chunky 16x16 pixel checkbox with crisp pixel checkmark.
fn draw_pixel_checkbox(ui: &mut egui::Ui, checked: bool) -> egui::Response {
    let side = 18.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();

    let bg = if checked { pal::TEAL } else { pal::BG_INPUT };
    let border = if checked || hovered {
        pal::CYAN
    } else {
        pal::BORDER
    };

    p.rect_filled(rect, CornerRadius::ZERO, bg);
    p.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(2.0, border),
        StrokeKind::Inside,
    );

    if checked {
        // Crisp 5-pixel staircase checkmark
        let c = pal::CYAN;
        let ox = rect.left() + 3.0;
        let oy = rect.top() + 3.0;
        let px = 2.0;
        for (gx, gy) in [
            (0.0, 3.0),
            (1.0, 4.0),
            (2.0, 3.0),
            (3.0, 2.0),
            (4.0, 1.0),
            (5.0, 0.0),
        ] {
            p.rect_filled(
                Rect::from_min_size(Pos2::new(ox + gx * px, oy + gy * px), Vec2::splat(px + 0.2)),
                CornerRadius::ZERO,
                c,
            );
        }
    }
    resp
}

/// Draws a tiny crisp pixel magnifying glass icon.
fn draw_pixel_magnifier(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    let p = ui.painter();
    let c = pal::CYAN;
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
            ArchChoice::Auto => "AUTO (PE)",
            ArchChoice::X64 => "X64",
            ArchChoice::X86 => "X86",
            ArchChoice::Arm64 => "ARM64",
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

struct QuickHdrApp {
    logo_tex: Option<TextureHandle>,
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

    running: bool,
    status: String,
    error: Option<String>,
    rx: Option<Receiver<WorkerMsg>>,
    mem_pdb: Option<CachedPdb>,

    output: String,
    output_lines: Vec<String>,
    summary: String,
    search: String,
    copied_until: Option<Instant>,
}

impl Default for QuickHdrApp {
    fn default() -> Self {
        let mut selected_set = HashSet::new();
        selected_set.insert("_EPROCESS".to_string());
        Self {
            logo_tex: None,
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

            running: false,
            status: "READY".to_string(),
            error: None,
            rx: None,
            mem_pdb: None,

            output: String::new(),
            output_lines: Vec::new(),
            summary: String::new(),
            search: String::new(),
            copied_until: None,
        }
    }
}

impl QuickHdrApp {
    fn ensure_assets(&mut self, ctx: &egui::Context) {
        if !self.theme_applied {
            apply_pixel_theme(ctx);
            self.theme_applied = true;
        }
        if self.logo_tex.is_none() {
            let img = rasterize_sprite(&LOGO_SPRITE, 3);
            self.logo_tex = Some(ctx.load_texture("logo_sprite", img, TextureOptions::NEAREST));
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
                    WorkerMsg::Status(s) => self.status = s.to_ascii_uppercase(),
                    WorkerMsg::TypesLoaded {
                        pdb_cache,
                        types,
                        elapsed_ms,
                    } => {
                        let count = types.len();
                        let label = pdb_cache.label.clone();
                        pending_catalog = Some((types, label));
                        self.mem_pdb = Some(pdb_cache);
                        self.status = format!("LOADED {count} TYPES ({elapsed_ms:.1} MS)");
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
                        let type_word = if count == 1 { "TYPE" } else { "TYPES" };
                        self.summary = format!(
                            "{count} {type_word}  |  {kb:.1} KB  |  {elapsed_ms:.1} MS  |  {}",
                            arch.label().to_ascii_uppercase()
                        );
                        self.status = format!("DONE IN {elapsed_ms:.1} MS");
                        self.error = None;
                        self.output_lines = header.lines().map(str::to_string).collect();
                        self.output = header;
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
                        self.status = "ERROR".to_string();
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
        self.status = "LOADING TYPES...".to_string();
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
        self.status = "STARTING...".to_string();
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
                    self.status = format!("SAVED -> {}", path.display());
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
            ui.label(
                RichText::new("TYPES")
                    .strong()
                    .color(pal::AMBER)
                    .size(13.5),
            );
            if !self.type_catalog.is_empty() {
                ui.label(
                    RichText::new(format!("[{}]", self.type_catalog.len()))
                        .size(12.5)
                        .color(pal::TEXT_DIM),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let lbl = if self.type_catalog.is_empty() {
                    "LOAD"
                } else {
                    "RELOAD"
                };
                if pixel_button(
                    ui,
                    lbl,
                    Vec2::new(72.0, 24.0),
                    pal::BG_SURFACE,
                    pal::BG_SURFACE_HI,
                    pal::BORDER_HI,
                    pal::BORDER_LO,
                    pal::CYAN,
                    !self.running,
                )
                .clicked()
                {
                    self.start_load_types(ctx);
                }
            });
        });

        let btn_text = match self.selected_types.len() {
            0 => "SELECT TYPES...  [v]".to_string(),
            1 => format!("{}  [v]", self.selected_types[0]),
            n => format!("{} +{}  [v]", self.selected_types[0], n - 1),
        };
        let btn_resp = pixel_button(
            ui,
            &btn_text,
            Vec2::new(ui.available_width(), 34.0),
            pal::BG_INPUT,
            pal::BG_SURFACE,
            pal::BORDER,
            pal::BORDER_HI,
            pal::TEXT,
            true,
        );

        let popup_id = btn_resp.id.with("type_picker_popup");
        if btn_resp.clicked() {
            Popup::toggle_id(ctx, popup_id);
        }
        let is_open_now = Popup::is_id_open(ctx, popup_id);
        if is_open_now && !self.popup_was_open {
            self.focus_search_next_frame = true;
            if self.filtered_indices.is_empty() && !self.type_catalog.is_empty() {
                self.rebuild_type_filter();
            }
        }
        self.popup_was_open = is_open_now;

        let popup_width = ui.available_width().max(420.0);
        let mut close_popup = false;

        Popup::from_response(&btn_resp)
            .id(popup_id)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(popup_width)
            .frame(
                egui::Frame::new()
                    .fill(pal::BG_PANEL)
                    .stroke(Stroke::new(2.0, pal::CYAN))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::same(10))
                    .shadow(Shadow {
                        offset: [4, 4],
                        blur: 0,
                        spread: 0,
                        color: Color32::from_rgba_unmultiplied(0, 0, 0, 220),
                    }),
            )
            .show(|ui| {
                ui.set_min_width(popup_width - 20.0);

                // Search bar with pixel magnifying glass
                egui::Frame::new()
                    .fill(pal::BG_INPUT)
                    .stroke(Stroke::new(2.0, pal::BORDER_HI))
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
                                        "search types..."
                                    }),
                            );
                            if self.focus_search_next_frame {
                                search_resp.request_focus();
                                self.focus_search_next_frame = false;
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
                        &format!("+ ADD \"{query_trimmed}\""),
                        Vec2::new(ui.available_width(), 28.0),
                        pal::TEAL_DARK,
                        pal::TEAL,
                        pal::CYAN,
                        pal::INK,
                        pal::TEXT,
                        true,
                    )
                    .clicked()
                    {
                        self.toggle_type(&query_trimmed);
                    }
                }

                ui.add_space(6.0);
                draw_pixel_divider(ui, pal::BORDER, pal::BG_INPUT);
                ui.add_space(4.0);

                if self.type_catalog.is_empty() {
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("NO TYPE LIST LOADED")
                                .size(14.0)
                                .color(pal::TEXT_DIM),
                        );
                        ui.add_space(8.0);
                        if pixel_button(
                            ui,
                            "LOAD TYPES",
                            Vec2::new(150.0, 32.0),
                            pal::TEAL,
                            pal::TEAL_HI,
                            pal::CYAN,
                            pal::TEAL_DARK,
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
                    let total = self.filtered_indices.len();
                    let mut toggle_name: Option<String> = None;

                    ScrollArea::vertical()
                        .max_height(320.0)
                        .auto_shrink([false, false])
                        .show_rows(ui, row_height, total, |ui, range| {
                            for row in range {
                                let idx = self.filtered_indices[row];
                                let entry = &self.type_catalog[idx];
                                let checked = self.selected_set.contains(&entry.name);

                                let row_width = ui.available_width();
                                let (row_rect, row_resp) = ui.allocate_exact_size(
                                    Vec2::new(row_width, row_height),
                                    Sense::click(),
                                );

                                let row_bg = if checked {
                                    pal::BG_ROW_SEL
                                } else if row_resp.hovered() {
                                    pal::BG_SURFACE_HI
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
                                        pal::CYAN,
                                    );
                                } else if row_resp.hovered() {
                                    ui.painter().rect_stroke(
                                        row_rect,
                                        CornerRadius::ZERO,
                                        Stroke::new(1.0, pal::BORDER_HI),
                                        StrokeKind::Inside,
                                    );
                                }

                                let mut child_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(row_rect.shrink2(Vec2::new(8.0, 0.0)))
                                        .layout(egui::Layout::left_to_right(Align::Center)),
                                );
                                child_ui.spacing_mut().item_spacing.x = 8.0;

                                let cb_resp = draw_pixel_checkbox(&mut child_ui, checked);

                                let (badge_fg, badge_bg, badge_txt) = match entry.kind {
                                    "struct" => (pal::SKY, pal::SKY_BG, "STRUCT"),
                                    "union" => (pal::AMBER, pal::AMBER_BG, "UNION "),
                                    _ => (pal::MINT, pal::MINT_BG, "ENUM  "),
                                };
                                egui::Frame::new()
                                    .fill(badge_bg)
                                    .stroke(Stroke::new(1.0, badge_fg))
                                    .corner_radius(CornerRadius::ZERO)
                                    .inner_margin(Margin::symmetric(5, 2))
                                    .show(&mut child_ui, |ui| {
                                        ui.label(
                                            RichText::new(badge_txt)
                                                .font(FontId::new(11.5, FontFamily::Monospace))
                                                .color(badge_fg),
                                        );
                                    });

                                child_ui.label(
                                    RichText::new(&entry.name)
                                        .font(FontId::new(15.0, FontFamily::Monospace))
                                        .color(if checked { pal::CYAN } else { pal::TEXT }),
                                );

                                if row_resp.clicked() || cb_resp.clicked() {
                                    toggle_name = Some(entry.name.clone());
                                }
                            }
                        });

                    if let Some(name) = toggle_name {
                        self.toggle_type(&name);
                    }
                }

                ui.add_space(6.0);
                draw_pixel_divider(ui, pal::BORDER, pal::BG_INPUT);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let count_text = if self.type_catalog.is_empty() {
                        format!("{} SELECTED", self.selected_types.len())
                    } else {
                        format!(
                            "{} / {}  •  {} SEL",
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
                            "DONE",
                            Vec2::new(68.0, 28.0),
                            pal::TEAL,
                            pal::TEAL_HI,
                            pal::CYAN,
                            pal::TEAL_DARK,
                            pal::TEXT,
                            true,
                        )
                        .clicked()
                        {
                            close_popup = true;
                        }
                        if pixel_button(
                            ui,
                            "CLEAR",
                            Vec2::new(72.0, 28.0),
                            pal::BG_SURFACE,
                            pal::RED_BG,
                            pal::BORDER_HI,
                            pal::BORDER_LO,
                            pal::RED,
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

        // Selected type chips
        if !self.selected_types.is_empty() {
            ui.add_space(5.0);
            let mut remove_name: Option<String> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                for name in &self.selected_types {
                    let resp = egui::Frame::new()
                        .fill(pal::BG_ROW_SEL)
                        .stroke(Stroke::new(1.5, pal::CYAN))
                        .corner_radius(CornerRadius::ZERO)
                        .inner_margin(Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("{name} ×"))
                                    .font(FontId::new(13.0, FontFamily::Monospace))
                                    .color(pal::CYAN),
                            )
                        })
                        .inner
                        .interact(Sense::click())
                        .on_hover_text("Click to remove");
                    if resp.clicked() {
                        remove_name = Some(name.clone());
                    }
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
                (SourceMode::Build, "BUILD"),
                (SourceMode::LocalPe, "PE IMG"),
                (SourceMode::LocalPdb, "PDB"),
            ] {
                let active = self.mode == mode;
                let resp = pixel_button(
                    ui,
                    label,
                    Vec2::new(tab_w, 30.0),
                    if active { pal::TEAL } else { pal::BG_SURFACE },
                    if active {
                        pal::TEAL_HI
                    } else {
                        pal::BG_SURFACE_HI
                    },
                    if active { pal::CYAN } else { pal::BORDER_HI },
                    if active {
                        pal::TEAL_DARK
                    } else {
                        pal::BORDER_LO
                    },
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

impl eframe::App for QuickHdrApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.ensure_assets(&ctx);
        self.poll_worker(&ctx);

        let generate_shortcut = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));

        egui::Panel::left("controls")
            .resizable(true)
            .default_size(345.0)
            .min_size(295.0)
            .frame(
                egui::Frame::new()
                    .fill(pal::BG_PANEL)
                    .stroke(Stroke::new(2.0, pal::BORDER))
                    .inner_margin(Margin::same(12)),
            )
            .show(ui, |ui| {
                // Header banner with pixel-art microchip sprite and hard-shadow title
                ui.horizontal(|ui| {
                    if let Some(tex) = &self.logo_tex {
                        ui.image((tex.id(), Vec2::splat(48.0)));
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let (title_rect, _) =
                            ui.allocate_exact_size(Vec2::new(165.0, 26.0), Sense::hover());
                        let font = FontId::new(24.0, FontFamily::Monospace);
                        ui.painter().text(
                            title_rect.left_center() + Vec2::new(2.0, 2.0),
                            egui::Align2::LEFT_CENTER,
                            "QUICKHDR",
                            font.clone(),
                            pal::INK,
                        );
                        ui.painter().text(
                            title_rect.left_center(),
                            egui::Align2::LEFT_CENTER,
                            "QUICKHDR",
                            font,
                            pal::CYAN,
                        );
                        ui.label(
                            RichText::new("PDB -> C HEADER  v0.1")
                                .size(11.5)
                                .color(pal::AMBER),
                        );
                    });
                });

                ui.add_space(6.0);
                draw_pixel_divider(ui, pal::TEAL, pal::BG_SURFACE_HI);
                ui.add_space(8.0);

                ui.label(
                    RichText::new("SOURCE")
                        .strong()
                        .color(pal::AMBER)
                        .size(13.5),
                );
                self.draw_source_tabs(ui);
                ui.add_space(6.0);

                let mut auto_load = false;
                match self.mode {
                    SourceMode::Build => {
                        ui.label(RichText::new("WINDOWS BUILD").size(12.5).color(pal::TEXT_DIM));
                        ui.add(
                            TextEdit::singleline(&mut self.build)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(8, 6))
                                .hint_text("26100 or 22621.4169"),
                        );
                        ui.add_space(3.0);
                        ui.label(RichText::new("MODULE").size(12.5).color(pal::TEXT_DIM));
                        ui.add(
                            TextEdit::singleline(&mut self.module)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(8, 6))
                                .hint_text("ntoskrnl.exe, ntdll.dll"),
                        );
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("ARCH").size(12.5).color(pal::TEXT_DIM));
                            egui::ComboBox::from_id_salt("arch_build")
                                .selected_text(match self.arch {
                                    ArchChoice::Auto => "X64",
                                    other => other.label(),
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.arch, ArchChoice::X64, "X64");
                                    ui.selectable_value(&mut self.arch, ArchChoice::X86, "X86");
                                    ui.selectable_value(&mut self.arch, ArchChoice::Arm64, "ARM64");
                                });
                        });
                    }
                    SourceMode::LocalPe => {
                        ui.label(RichText::new("PE FILE").size(12.5).color(pal::TEXT_DIM));
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.pe_path)
                                    .desired_width(ui.available_width() - 82.0)
                                    .margin(Margin::symmetric(8, 6))
                                    .hint_text("C:\\Windows\\System32\\ntoskrnl.exe"),
                            );
                            if pixel_button(
                                ui,
                                "OPEN",
                                Vec2::new(72.0, 30.0),
                                pal::BG_SURFACE,
                                pal::BG_SURFACE_HI,
                                pal::BORDER_HI,
                                pal::BORDER_LO,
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
                            ui.label(RichText::new("ARCH").size(12.5).color(pal::TEXT_DIM));
                            egui::ComboBox::from_id_salt("arch_pe")
                                .selected_text(self.arch.label())
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.arch,
                                        ArchChoice::Auto,
                                        "AUTO (PE)",
                                    );
                                    ui.selectable_value(&mut self.arch, ArchChoice::X64, "X64");
                                    ui.selectable_value(&mut self.arch, ArchChoice::X86, "X86");
                                    ui.selectable_value(&mut self.arch, ArchChoice::Arm64, "ARM64");
                                });
                        });
                    }
                    SourceMode::LocalPdb => {
                        ui.label(RichText::new("PDB FILE").size(12.5).color(pal::TEXT_DIM));
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.pdb_path)
                                    .desired_width(ui.available_width() - 82.0)
                                    .margin(Margin::symmetric(8, 6))
                                    .hint_text("ntkrnlmp.pdb"),
                            );
                            if pixel_button(
                                ui,
                                "OPEN",
                                Vec2::new(72.0, 30.0),
                                pal::BG_SURFACE,
                                pal::BG_SURFACE_HI,
                                pal::BORDER_HI,
                                pal::BORDER_LO,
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
                            ui.label(RichText::new("ARCH").size(12.5).color(pal::TEXT_DIM));
                            egui::ComboBox::from_id_salt("arch_pdb")
                                .selected_text(match self.arch {
                                    ArchChoice::Auto => "X64",
                                    other => other.label(),
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.arch, ArchChoice::X64, "X64");
                                    ui.selectable_value(&mut self.arch, ArchChoice::X86, "X86");
                                    ui.selectable_value(&mut self.arch, ArchChoice::Arm64, "ARM64");
                                });
                        });
                    }
                }
                if auto_load {
                    self.start_load_types(&ctx);
                }

                ui.add_space(8.0);
                draw_pixel_divider(ui, pal::BORDER, pal::BG_PANEL);
                ui.add_space(6.0);

                self.show_type_picker(ui, &ctx);

                ui.add_space(8.0);
                draw_pixel_divider(ui, pal::BORDER, pal::BG_PANEL);
                ui.add_space(4.0);

                for (flag, label) in [
                    (&mut self.include_offsets, "OFFSET COMMENTS"),
                    (&mut self.follow_pointers, "FOLLOW POINTERS"),
                    (&mut self.use_cache, "USE LOCAL CACHE"),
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

                ui.add_space(4.0);
                ui.collapsing(RichText::new("ADVANCED").size(12.5).color(pal::TEXT_DIM), |ui| {
                    ui.label(RichText::new("SYMBOL SERVER").size(11.5).color(pal::TEXT_DIM));
                    ui.add(
                        TextEdit::singleline(&mut self.symbol_server)
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(6, 5)),
                    );
                    ui.add_space(3.0);
                    ui.label(RichText::new("CACHE DIR").size(11.5).color(pal::TEXT_DIM));
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.cache_dir)
                                .desired_width(ui.available_width() - 78.0)
                                .margin(Margin::symmetric(6, 5)),
                        );
                        if pixel_button(
                            ui,
                            "DIR",
                            Vec2::new(68.0, 28.0),
                            pal::BG_SURFACE,
                            pal::BG_SURFACE_HI,
                            pal::BORDER_HI,
                            pal::BORDER_LO,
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
                    "WORKING..."
                } else {
                    "GENERATE  [CTRL+ENTER]"
                };
                if (pixel_button(
                    ui,
                    gen_label,
                    Vec2::new(ui.available_width(), 38.0),
                    pal::TEAL,
                    pal::TEAL_HI,
                    pal::CYAN,
                    pal::TEAL_DARK,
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
                        ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    let led_color = if self.running {
                        let t = ctx.input(|i| i.time);
                        if (t * 6.0) as i64 % 2 == 0 {
                            pal::AMBER
                        } else {
                            pal::CYAN
                        }
                    } else if self.error.is_some() {
                        pal::RED
                    } else {
                        pal::MINT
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
                    ui.label(
                        RichText::new(format!("PDB: {}", self.loaded_pdb_label))
                            .size(11.5)
                            .color(pal::TEXT_DIM),
                    );
                }

                if let Some(err) = &self.error {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(pal::RED_BG)
                        .stroke(Stroke::new(2.0, pal::RED))
                        .corner_radius(CornerRadius::ZERO)
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(err).color(pal::RED).size(12.5));
                        });
                }
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(pal::BG_DEEP)
                    .inner_margin(Margin::same(10)),
            )
            .show(ui, |ui| {
                // Top pixel toolbar
                egui::Frame::new()
                    .fill(pal::BG_PANEL)
                    .stroke(Stroke::new(2.0, pal::BORDER))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let copied = self.copied_until.is_some_and(|t| Instant::now() < t);
                            if pixel_button(
                                ui,
                                if copied { "COPIED!" } else { "COPY" },
                                Vec2::new(82.0, 28.0),
                                if copied { pal::TEAL } else { pal::BG_SURFACE },
                                pal::BG_SURFACE_HI,
                                if copied { pal::MINT } else { pal::BORDER_HI },
                                pal::BORDER_LO,
                                if copied { pal::MINT } else { pal::TEXT },
                                !self.output.is_empty(),
                            )
                            .clicked()
                            {
                                ctx.copy_text(self.output.clone());
                                self.copied_until = Some(Instant::now() + Duration::from_secs(1));
                            }
                            if pixel_button(
                                ui,
                                "SAVE AS",
                                Vec2::new(88.0, 28.0),
                                pal::BG_SURFACE,
                                pal::BG_SURFACE_HI,
                                pal::BORDER_HI,
                                pal::BORDER_LO,
                                pal::TEXT,
                                !self.output.is_empty(),
                            )
                            .clicked()
                            {
                                self.save_output();
                            }

                            ui.add_space(6.0);
                            draw_pixel_magnifier(ui);
                            ui.add(
                                TextEdit::singleline(&mut self.search)
                                    .desired_width(190.0)
                                    .margin(Margin::symmetric(8, 5))
                                    .hint_text("filter output..."),
                            );

                            if !self.summary.is_empty() {
                                ui.with_layout(
                                    egui::Layout::right_to_left(Align::Center),
                                    |ui| {
                                        egui::Frame::new()
                                            .fill(pal::BG_INPUT)
                                            .stroke(Stroke::new(1.5, pal::BORDER))
                                            .corner_radius(CornerRadius::ZERO)
                                            .inner_margin(Margin::symmetric(8, 4))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(&self.summary)
                                                        .size(12.5)
                                                        .color(pal::CYAN),
                                                );
                                            });
                                    },
                                );
                            }
                        });
                    });

                ui.add_space(6.0);

                if self.output_lines.is_empty() {
                    let avail = ui.available_rect_before_wrap();
                    // Subtle retro pixel dot grid in empty viewport
                    let step = 16.0;
                    let p = ui.painter();
                    let mut y = avail.top() + 8.0;
                    while y < avail.bottom() {
                        let mut x = avail.left() + 8.0;
                        while x < avail.right() {
                            p.rect_filled(
                                Rect::from_min_size(Pos2::new(x, y), Vec2::splat(2.0)),
                                CornerRadius::ZERO,
                                Color32::from_rgba_unmultiplied(0x4a, 0x44, 0x78, 55),
                            );
                            x += step;
                        }
                        y += step;
                    }

                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space((avail.height() * 0.25).max(20.0));
                            if let Some(tex) = &self.empty_tex {
                                ui.image((tex.id(), Vec2::splat(112.0)));
                            }
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("INSERT BUILD, PE, OR PDB")
                                    .font(FontId::new(16.0, FontFamily::Monospace))
                                    .color(pal::CYAN),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("PRESS [GENERATE] OR CTRL+ENTER")
                                    .size(13.5)
                                    .color(pal::TEXT_DIM),
                            );
                        });
                    });
                    return;
                }

                let needle = self.search.trim().to_ascii_lowercase();
                let filtered_indices: Vec<usize> = if needle.is_empty() {
                    (0..self.output_lines.len()).collect()
                } else {
                    self.output_lines
                        .iter()
                        .enumerate()
                        .filter(|(_, ln)| ln.to_ascii_lowercase().contains(&needle))
                        .map(|(i, _)| i)
                        .collect()
                };

                let font_id = FontId::new(14.5, FontFamily::Monospace);
                let row_height = 20.0;
                let total_rows = filtered_indices.len();

                egui::Frame::new()
                    .fill(pal::BG_INPUT)
                    .stroke(Stroke::new(2.0, pal::BORDER))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ScrollArea::both()
                            .auto_shrink([false, false])
                            .show_rows(ui, row_height, total_rows, |ui, row_range| {
                                for row_idx in row_range {
                                    let line_idx = filtered_indices[row_idx];
                                    let line = &self.output_lines[line_idx];
                                    let job = highlight_c_line(line, &font_id);
                                    ui.label(job);
                                }
                            });
                    });
            });
    }
}

fn highlight_c_line(line: &str, font: &FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    let trimmed = line.trim_start();

    if trimmed.starts_with("//") {
        job.append(
            line,
            0.0,
            egui::TextFormat::simple(font.clone(), pal::COMMENT),
        );
        return job;
    }
    if trimmed.starts_with('#') {
        job.append(
            line,
            0.0,
            egui::TextFormat::simple(font.clone(), pal::AMBER),
        );
        return job;
    }

    let (code, comment) = if let Some(idx) = line.find("/*") {
        (&line[..idx], Some(&line[idx..]))
    } else {
        (line, None)
    };

    let mut pos = 0;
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
                pal::PINK
            } else if is_primitive(word) {
                pal::SKY
            } else {
                pal::TEXT
            };
            job.append(word, 0.0, egui::TextFormat::simple(font.clone(), color));
        } else if b.is_ascii_digit() {
            let start = pos;
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_hexdigit() || bytes[pos] == b'x' || bytes[pos] == b'X')
            {
                pos += 1;
            }
            job.append(
                &code[start..pos],
                0.0,
                egui::TextFormat::simple(font.clone(), pal::MINT),
            );
        } else {
            let start = pos;
            pos += 1;
            while pos < bytes.len()
                && !(bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
            {
                pos += 1;
            }
            job.append(
                &code[start..pos],
                0.0,
                egui::TextFormat::simple(font.clone(), pal::TEXT_DIM),
            );
        }
    }

    if let Some(c) = comment {
        job.append(c, 0.0, egui::TextFormat::simple(font.clone(), pal::COMMENT));
    }
    job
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
            .with_title("QUICKHDR")
            .with_icon(make_window_icon())
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([820.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "quickhdr",
        options,
        Box::new(|_cc| Ok(Box::new(QuickHdrApp::default()))),
    )
}
