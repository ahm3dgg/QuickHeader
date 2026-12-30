#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, Popup, PopupCloseBehavior, RichText, ScrollArea, TextEdit, text::LayoutJob};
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
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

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

struct QuickHdrApp {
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
            status: "Ready".to_string(),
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

        self.filtered_indices.reserve(prefix_hits.len() + sub_hits.len());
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
                        self.status = format!("Loaded {count} types in {elapsed_ms:.1} ms");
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
                            "{count} {type_word}  |  {kb:.1} KB  |  {elapsed_ms:.1} ms  |  {}  |  {pdb_label}",
                            arch.label()
                        );
                        self.status = format!("Done in {elapsed_ms:.1} ms");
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
            ui.label(RichText::new("Types").strong());
            if !self.type_catalog.is_empty() {
                ui.label(
                    RichText::new(format!("({})", self.type_catalog.len()))
                        .small()
                        .weak(),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.running,
                        egui::Button::new(if self.type_catalog.is_empty() {
                            "Load types"
                        } else {
                            "Reload"
                        })
                        .small(),
                    )
                    .clicked()
                {
                    self.start_load_types(ctx);
                }
            });
        });

        let btn_text = match self.selected_types.len() {
            0 => "Select types...".to_string(),
            1 => format!("{}  ▾", self.selected_types[0]),
            n => format!("{} + {} more  ▾", self.selected_types[0], n - 1),
        };
        let btn = egui::Button::new(btn_text).min_size(egui::vec2(ui.available_width(), 28.0));
        let btn_resp = ui.add(btn);

        let popup_id = btn_resp.id.with("type_picker_popup");
        let is_open_now = Popup::is_id_open(ctx, popup_id);
        if is_open_now && !self.popup_was_open {
            self.focus_search_next_frame = true;
            if self.filtered_indices.is_empty() && !self.type_catalog.is_empty() {
                self.rebuild_type_filter();
            }
        }
        self.popup_was_open = is_open_now;

        let mut close_popup = false;
        Popup::menu(&btn_resp)
            .id(popup_id)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(ui.available_width().max(300.0))
            .show(|ui| {
                ui.set_min_width(290.0);
                let search_id = ui.scope_id().with("type_search_box");
                let search_resp = ui.add(
                    TextEdit::singleline(&mut self.type_search)
                        .id(search_id)
                        .desired_width(f32::INFINITY)
                        .hint_text(if self.type_catalog.is_empty() {
                            "Load types or type a name to add..."
                        } else {
                            "Search types..."
                        }),
                );
                if self.focus_search_next_frame {
                    search_resp.request_focus();
                    self.focus_search_next_frame = false;
                }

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
                    && ui
                        .button(format!("+ Add \"{query_trimmed}\""))
                        .clicked()
                {
                    self.toggle_type(&query_trimmed);
                }

                ui.separator();

                if self.type_catalog.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("No type list loaded yet.")
                            .small()
                            .weak(),
                    );
                    if ui
                        .add_enabled(!self.running, egui::Button::new("Load types from source"))
                        .clicked()
                    {
                        self.start_load_types(ctx);
                    }
                    ui.add_space(4.0);
                } else {
                    let row_height = 22.0;
                    let total = self.filtered_indices.len();
                    let mut toggle_name: Option<String> = None;

                    ScrollArea::vertical()
                        .max_height(260.0)
                        .auto_shrink([false, false])
                        .show_rows(ui, row_height, total, |ui, range| {
                            for row in range {
                                let idx = self.filtered_indices[row];
                                let entry = &self.type_catalog[idx];
                                let mut checked = self.selected_set.contains(&entry.name);
                                let kind_color = match entry.kind {
                                    "struct" => Color32::from_rgb(114, 178, 245),
                                    "union" => Color32::from_rgb(224, 168, 108),
                                    _ => Color32::from_rgb(142, 206, 138),
                                };
                                ui.horizontal(|ui| {
                                    ui.set_height(row_height);
                                    if ui.checkbox(&mut checked, "").changed() {
                                        toggle_name = Some(entry.name.clone());
                                    }
                                    ui.label(
                                        RichText::new(format!("{:<6}", entry.kind))
                                            .monospace()
                                            .small()
                                            .color(kind_color),
                                    );
                                    let name_resp = ui.selectable_label(
                                        checked,
                                        RichText::new(&entry.name).monospace().small(),
                                    );
                                    if name_resp.clicked() {
                                        toggle_name = Some(entry.name.clone());
                                    }
                                });
                            }
                        });

                    if let Some(name) = toggle_name {
                        self.toggle_type(&name);
                    }
                }

                ui.separator();
                ui.horizontal(|ui| {
                    let count_text = if self.type_catalog.is_empty() {
                        format!("{} selected", self.selected_types.len())
                    } else {
                        format!(
                            "{} / {}  •  {} selected",
                            self.filtered_indices.len(),
                            self.type_catalog.len(),
                            self.selected_types.len()
                        )
                    };
                    ui.label(RichText::new(count_text).small().weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Done").clicked() {
                            close_popup = true;
                        }
                        if ui
                            .add_enabled(
                                !self.selected_types.is_empty(),
                                egui::Button::new("Clear").small(),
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
            ui.add_space(4.0);
            let mut remove_name: Option<String> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for name in &self.selected_types {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!("{name}  ×")).monospace().small(),
                            )
                            .corner_radius(3),
                        )
                        .on_hover_text("Remove")
                        .clicked()
                    {
                        remove_name = Some(name.clone());
                    }
                }
            });
            if let Some(name) = remove_name {
                self.toggle_type(&name);
            }
        }
    }
}

impl eframe::App for QuickHdrApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_worker(&ctx);

        let generate_shortcut = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));

        egui::Panel::left("controls")
            .resizable(true)
            .default_size(330.0)
            .min_size(270.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.heading("quickhdr");
                ui.label(
                    RichText::new("Windows PDB → self-contained C header")
                        .small()
                        .weak(),
                );
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                ui.label(RichText::new("Source").strong());
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.mode, SourceMode::Build, "Build");
                    ui.selectable_value(&mut self.mode, SourceMode::LocalPe, "PE image");
                    ui.selectable_value(&mut self.mode, SourceMode::LocalPdb, "Local PDB");
                });
                ui.add_space(6.0);

                let mut auto_load = false;
                match self.mode {
                    SourceMode::Build => {
                        ui.label("Windows build");
                        ui.add(
                            TextEdit::singleline(&mut self.build)
                                .desired_width(f32::INFINITY)
                                .hint_text("e.g. 26100 or 22621.4169"),
                        );
                        ui.add_space(4.0);
                        ui.label("Module");
                        ui.add(
                            TextEdit::singleline(&mut self.module)
                                .desired_width(f32::INFINITY)
                                .hint_text("ntoskrnl.exe, ntdll.dll..."),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Arch");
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
                        ui.label("PE file");
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.pe_path)
                                    .desired_width(ui.available_width() - 68.0)
                                    .hint_text("C:\\Windows\\System32\\ntoskrnl.exe"),
                            );
                            if ui.button("Browse").clicked()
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
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Arch");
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
                        ui.label("PDB file");
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.pdb_path)
                                    .desired_width(ui.available_width() - 68.0)
                                    .hint_text("ntkrnlmp.pdb"),
                            );
                            if ui.button("Browse").clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .add_filter("PDB symbols", &["pdb"])
                                    .add_filter("All files", &["*"])
                                    .pick_file()
                            {
                                self.pdb_path = path.display().to_string();
                                auto_load = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Arch");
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

                ui.add_space(10.0);
                self.show_type_picker(ui, &ctx);

                ui.add_space(8.0);
                ui.checkbox(&mut self.include_offsets, "Offset comments");
                ui.checkbox(&mut self.follow_pointers, "Follow pointers");
                ui.checkbox(&mut self.use_cache, "Use cache");

                ui.add_space(4.0);
                ui.collapsing("Advanced", |ui| {
                    ui.label("Symbol server");
                    ui.add(
                        TextEdit::singleline(&mut self.symbol_server).desired_width(f32::INFINITY),
                    );
                    ui.add_space(4.0);
                    ui.label("Cache directory");
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.cache_dir)
                                .desired_width(ui.available_width() - 68.0),
                        );
                        if ui.button("Browse").clicked()
                            && let Some(dir) = rfd::FileDialog::new().pick_folder()
                        {
                            self.cache_dir = dir.display().to_string();
                        }
                    });
                });

                ui.add_space(10.0);
                let btn = egui::Button::new(RichText::new(if self.running {
                    "Working..."
                } else {
                    "Generate  (Ctrl+Enter)"
                }))
                .min_size(egui::vec2(ui.available_width(), 32.0));
                if (ui.add_enabled(!self.running, btn).clicked() || generate_shortcut)
                    && !self.running
                {
                    self.start_generate(&ctx);
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if self.running {
                        ui.spinner();
                    }
                    ui.label(RichText::new(&self.status).small().weak());
                });

                if !self.loaded_pdb_label.is_empty() {
                    ui.label(
                        RichText::new(format!("Loaded: {}", self.loaded_pdb_label))
                            .small()
                            .weak(),
                    );
                }

                if let Some(err) = &self.error {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(60, 22, 24))
                        .corner_radius(4)
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(err)
                                    .color(Color32::from_rgb(255, 165, 165))
                                    .small(),
                            );
                        });
                }
            });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                let copy_label = if self.copied_until.is_some_and(|t| Instant::now() < t) {
                    "Copied"
                } else {
                    "Copy"
                };
                if ui
                    .add_enabled(!self.output.is_empty(), egui::Button::new(copy_label))
                    .clicked()
                {
                    ctx.copy_text(self.output.clone());
                    self.copied_until = Some(Instant::now() + Duration::from_secs(1));
                }
                if ui
                    .add_enabled(!self.output.is_empty(), egui::Button::new("Save As..."))
                    .clicked()
                {
                    self.save_output();
                }

                ui.separator();
                ui.label(RichText::new("Filter").small().weak());
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .desired_width(180.0)
                        .hint_text("search lines..."),
                );

                if !self.summary.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(&self.summary).small().weak());
                    });
                }
            });
            ui.separator();

            if self.output_lines.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new("Pick a build, PE image, or PDB and hit Generate.").weak(),
                    );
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

            let font_id = egui::FontId::monospace(13.0);
            let row_height = ui.text_style_height(&egui::TextStyle::Monospace).max(15.0);
            let total_rows = filtered_indices.len();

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
    }
}

fn highlight_c_line(line: &str, font: &egui::FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    let trimmed = line.trim_start();
    let fg_normal = Color32::from_rgb(220, 224, 232);
    let fg_comment = Color32::from_rgb(112, 134, 118);
    let fg_preproc = Color32::from_rgb(198, 138, 224);
    let fg_kw = Color32::from_rgb(114, 178, 245);

    if trimmed.starts_with("//") {
        job.append(
            line,
            0.0,
            egui::TextFormat::simple(font.clone(), fg_comment),
        );
        return job;
    }
    if trimmed.starts_with('#') {
        job.append(
            line,
            0.0,
            egui::TextFormat::simple(font.clone(), fg_preproc),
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
            let color = if is_highlight_keyword(word) {
                fg_kw
            } else {
                fg_normal
            };
            job.append(word, 0.0, egui::TextFormat::simple(font.clone(), color));
        } else {
            let start = pos;
            pos += 1;
            while pos < bytes.len()
                && !(bytes[pos].is_ascii_alphabetic() || bytes[pos] == b'_')
            {
                pos += 1;
            }
            job.append(
                &code[start..pos],
                0.0,
                egui::TextFormat::simple(font.clone(), fg_normal),
            );
        }
    }

    if let Some(c) = comment {
        job.append(c, 0.0, egui::TextFormat::simple(font.clone(), fg_comment));
    }
    job
}

fn is_highlight_keyword(word: &str) -> bool {
    matches!(
        word,
        "struct"
            | "union"
            | "enum"
            | "typedef"
            | "const"
            | "volatile"
            | "unsigned"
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
            .with_title("quickhdr")
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "quickhdr",
        options,
        Box::new(|_cc| Ok(Box::new(QuickHdrApp::default()))),
    )
}
