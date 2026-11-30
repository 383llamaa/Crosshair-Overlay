//! Settings window (child viewport): Presets tab + Customization tab.
use crate::{app::{App, Tab}, config::*, overlay};
use eframe::egui::{
    self, vec2, Align2, Button, Color32, CollapsingHeader, ComboBox, DragValue, FontId, Key, RichText,
    ScrollArea, Sense, Slider, Stroke, TextEdit, Ui,
};
use std::sync::atomic::Ordering::Relaxed;

pub fn show_settings(app: &mut App, ctx: &egui::Context) {
    top_bar(app, ctx);
    egui::TopBottomPanel::bottom("status").show(ctx, |ui| match &app.status {
        Some((ok, msg)) => { ui.colored_label(if *ok { Color32::LIGHT_GREEN } else { Color32::from_rgb(255, 110, 110) }, msg); }
        None => { ui.weak("Ready"); }
    });
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut app.tab, Tab::Presets, "Presets");
            ui.selectable_value(&mut app.tab, Tab::Customize, "Customization");
            ui.selectable_value(&mut app.tab, Tab::Settings, "Settings");
        });
        ui.separator();
        match app.tab {
            Tab::Presets => presets_tab(app, ui),
            Tab::Customize => customize_tab(app, ui),
            Tab::Settings => settings_tab(app, ui),
        }
    });
}

fn top_bar(app: &mut App, ctx: &egui::Context) {
    egui::TopBottomPanel::top("top").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let on = app.visible.load(Relaxed);
            let fill = if on { Color32::from_rgb(30, 110, 50) } else { Color32::from_rgb(120, 45, 45) };
            let label = RichText::new(if on { "Crosshair: ON" } else { "Crosshair: OFF" }).strong();
            if ui.add(Button::new(label).fill(fill).min_size(vec2(140.0, 26.0))).clicked() {
                app.set_visible(!on);
            }
            ui.separator();
            ui.label("Hotkey:");
            let r = ui.add(TextEdit::singleline(&mut app.hotkey_text).desired_width(120.0).hint_text("F7 / Ctrl+Shift+X"));
            if ui.button("Apply").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
                app.apply_hotkey();
            }
        });
        ui.horizontal(|ui| {
            let idx = app.monitor_index();
            ComboBox::from_label("Monitor").selected_text(app.monitors[idx].label(idx)).show_ui(ui, |ui| {
                for (i, m) in app.monitors.iter().enumerate() {
                    if ui.selectable_label(i == idx, m.label(i)).clicked() { app.monitor = Some(i); }
                }
            });
            if ui.small_button("Refresh").clicked() { app.monitors = overlay::monitors(); }
            ui.separator();
            ui.checkbox(&mut app.click_through, "Click-through (lock)")
                .on_hover_text("When off, the overlay window captures mouse clicks. Keep on while gaming.");
        });
        ui.add_space(4.0);
    });
}

// ---------------------------------------------------------------- presets tab

fn tile(ui: &mut Ui, cfg: &CrosshairConfig, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(96.0, 96.0), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 6.0, Color32::from_gray(if resp.hovered() { 120 } else { 100 })); // mid-gray: white & black both visible
    if selected { p.rect_stroke(rect, 6.0, Stroke::new(2.5_f32, Color32::from_rgb(90, 170, 255))); }
    overlay::draw(&p, rect.center() - vec2(0.0, 8.0), ui.ctx().pixels_per_point(), cfg);
    p.text(egui::pos2(rect.center().x, rect.bottom() - 9.0), Align2::CENTER_CENTER, &cfg.name, FontId::proportional(11.0), Color32::WHITE);
    resp.on_hover_text(&cfg.name)
}

fn presets_tab(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if ui.button("Import .json / .png").clicked() { app.import_files(); }
        if ui.button("Export Current as .json").clicked() { app.export_json(); }
        if ui.button("Save Current as Preset").clicked() { app.save_current_as_preset(); }
    });
    ui.separator();
    let mut chosen: Option<CrosshairConfig> = None;
    let mut remove: Option<usize> = None;
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for g in &app.groups {
            ui.heading(g.title);
            ui.horizontal_wrapped(|ui| {
                for c in &g.items {
                    if tile(ui, c, c.same_look(&app.cfg)).clicked() { chosen = Some(c.clone()); }
                }
            });
            ui.add_space(8.0);
        }
        ui.heading("My / Imported");
        if app.custom.is_empty() { ui.weak("Nothing here yet. Import (or drag & drop) a .json / .png, or save the current crosshair as a preset."); }
        ui.horizontal_wrapped(|ui| {
            for (i, c) in app.custom.iter().enumerate() {
                let r = tile(ui, c, c.same_look(&app.cfg));
                if r.clicked() { chosen = Some(c.clone()); }
                r.context_menu(|ui| {
                    if ui.button("Delete").clicked() { remove = Some(i); ui.close_menu(); }
                });
            }
        });
        if !app.custom.is_empty() { ui.weak("Right-click a custom preset to delete it."); }
    });
    if let Some(c) = chosen { app.apply_preset(c); }
    if let Some(i) = remove { app.custom.remove(i); app.persist_custom(); }
}

// ------------------------------------------------------------ customization tab

fn slider(ui: &mut Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>, step: f64) -> bool {
    ui.add(Slider::new(v, range).text(label).step_by(step)).changed()
}

/// RGBA color picker + explicit opacity slider.
fn color_row(ui: &mut Ui, label: &str, c: &mut Rgba) {
    ui.horizontal(|ui| {
        ui.color_edit_button_srgba_unmultiplied(c);
        ui.label(label);
        let mut pct = c[3] as f32 / 255.0 * 100.0;
        if ui.add(Slider::new(&mut pct, 0.0..=100.0).suffix("%").text("opacity")).changed() {
            c[3] = (pct / 100.0 * 255.0).round() as u8;
        }
    });
}

fn customize_tab(app: &mut App, ui: &mut Ui) {
    let mut load_png = false;
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // Live preview
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(420.0), 130.0), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 6.0, Color32::from_gray(100));
        overlay::draw(&p, rect.center(), ui.ctx().pixels_per_point(), &app.cfg);

        let cfg = &mut app.cfg;
        ui.horizontal(|ui| { ui.label("Name:"); ui.add(TextEdit::singleline(&mut cfg.name).desired_width(220.0)); });

        ui.horizontal_wrapped(|ui| {
            ui.label("Shape mode:");
            for m in ShapeMode::ALL {
                if ui.selectable_label(cfg.shape == m, m.label()).clicked() { cfg.shape = m; cfg.apply_shape(); }
            }
        });
        ui.separator();

        CollapsingHeader::new("Center dot").default_open(true).show(ui, |ui| {
            let d = &mut cfg.dot;
            ui.checkbox(&mut d.enabled, "Enabled");
            slider(ui, "Radius", &mut d.radius, 0.5..=30.0, 0.5);
            slider(ui, "Outline thickness", &mut d.outline_thickness, 0.0..=10.0, 1.0);
            color_row(ui, "Color", &mut d.color);
            color_row(ui, "Outline color", &mut d.outline_color);
        });

        CollapsingHeader::new("Lines / arms").default_open(true).show(ui, |ui| {
            let a = &mut cfg.arms;
            ui.horizontal(|ui| {
                ui.label("Style:");
                ui.selectable_value(&mut a.style, ArmStyle::Plus, "Plus (+)");
                ui.selectable_value(&mut a.style, ArmStyle::Diagonal, "Diagonal (X)");
            });
            ui.horizontal(|ui| {
                ui.label("Arms:");
                ui.checkbox(&mut a.top.enabled, "Top");
                ui.checkbox(&mut a.bottom.enabled, "Bottom");
                ui.checkbox(&mut a.left.enabled, "Left");
                ui.checkbox(&mut a.right.enabled, "Right");
            });
            if ui.checkbox(&mut a.linked, "Link arm size (edit all together)").changed() && a.linked { a.sync_from_top(); }
            if a.linked {
                let mut t = a.top.clone();
                let mut ch = slider(ui, "Center gap", &mut t.gap, 0.0..=60.0, 1.0);
                ch |= slider(ui, "Length", &mut t.length, 1.0..=100.0, 1.0);
                ch |= slider(ui, "Thickness", &mut t.thickness, 1.0..=20.0, 1.0);
                if ch { for arm in a.arms_mut() { arm.gap = t.gap; arm.length = t.length; arm.thickness = t.thickness; } }
            } else {
                for (name, arm) in [("Top", &mut a.top), ("Bottom", &mut a.bottom), ("Left", &mut a.left), ("Right", &mut a.right)] {
                    ui.collapsing(format!("{name} arm"), |ui| {
                        slider(ui, "Center gap", &mut arm.gap, 0.0..=60.0, 1.0);
                        slider(ui, "Length", &mut arm.length, 1.0..=100.0, 1.0);
                        slider(ui, "Thickness", &mut arm.thickness, 1.0..=20.0, 1.0);
                    });
                }
            }
            slider(ui, "Outline thickness", &mut a.outline_thickness, 0.0..=10.0, 1.0);
            color_row(ui, "Color", &mut a.color);
            color_row(ui, "Outline color", &mut a.outline_color);
        });

        CollapsingHeader::new("Circle / ring").default_open(true).show(ui, |ui| {
            let r = &mut cfg.ring;
            ui.horizontal(|ui| { ui.checkbox(&mut r.enabled, "Enabled"); ui.checkbox(&mut r.filled, "Filled"); });
            slider(ui, "Radius", &mut r.radius, 1.0..=100.0, 0.5);
            slider(ui, "Line thickness", &mut r.thickness, 0.5..=20.0, 0.5);
            color_row(ui, "Color", &mut r.color);
        });

        CollapsingHeader::new("Image (PNG)").default_open(false).show(ui, |ui| {
            let im = &mut cfg.image;
            ui.horizontal(|ui| {
                ui.checkbox(&mut im.enabled, "Enabled");
                if ui.button("Load PNG...").clicked() { load_png = true; }
                if ui.button("Remove").clicked() { im.enabled = false; im.png.clear(); }
            });
            slider(ui, "Scale", &mut im.scale, 0.1..=8.0, 0.05);
            slider(ui, "Opacity", &mut im.opacity, 0.0..=1.0, 0.01);
            if im.png.is_empty() { ui.weak("No image loaded. Transparent PNGs work best (max 1024x1024)."); }
        });

        CollapsingHeader::new("Position offset").default_open(true).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("X:"); ui.add(DragValue::new(&mut cfg.offset_x).speed(0.25).suffix(" px"));
                ui.label("Y:"); ui.add(DragValue::new(&mut cfg.offset_y).speed(0.25).suffix(" px"));
                if ui.button("Reset to Center").clicked() { cfg.offset_x = 0.0; cfg.offset_y = 0.0; }
            });
        });

        cfg.sanitize(); // keep every typed/dragged value within safe bounds
    });
    if load_png { app.load_png_into_current(); }
}

// ------------------------------------------------------------------ settings tab

fn settings_tab(app: &mut App, ui: &mut Ui) {
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // Edit the shared config in place (no per-frame clones). The watcher thread only
        // waits for this lock for the duration of one UI frame.
        let mut guard = app.auto.cfg.lock().unwrap_or_else(|e| e.into_inner());
        let a = &mut *guard;

        ui.heading("Per-program crosshairs");
        ui.checkbox(&mut a.enabled, "Enable automatic switching");
        ui.checkbox(&mut a.only_when_focused, "Only while the program is the active window");
        ui.weak("When a listed program is running, its crosshair is selected and shown. When none is running, the crosshair is hidden. The hotkey can still toggle it manually in between.");
        let active = app.auto.active.lock().unwrap_or_else(|e| e.into_inner()).clone();
        ui.label(match active {
            Some(e) => format!("Active program: {e}"),
            None => "Active program: none".to_string(),
        });
        ui.separator();

        let choices: Vec<&CrosshairConfig> = app.groups.iter().flat_map(|g| g.items.iter()).chain(app.custom.iter()).collect();
        let mut remove: Option<usize> = None;

        if a.rules.is_empty() { ui.weak("No programs yet. Add one below."); }
        for (i, r) in a.rules.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut r.enabled, "");
                    ui.add(TextEdit::singleline(&mut r.exe).desired_width(150.0).hint_text("game.exe"));
                    ComboBox::from_label("").selected_text(r.crosshair.name.clone()).width(170.0).show_ui(ui, |ui| {
                        for c in &choices {
                            if ui.selectable_label(c.same_look(&r.crosshair), c.name.as_str()).clicked() {
                                r.crosshair = (*c).clone();
                            }
                        }
                    });
                    if ui.button("Use current").on_hover_text("Use the crosshair you are editing right now").clicked() {
                        r.crosshair = app.cfg.clone();
                    }
                    if ui.button("Remove").clicked() { remove = Some(i); }
                });
            });
        }
        if let Some(i) = remove { a.rules.remove(i); }

        ui.separator();
        ui.label(RichText::new("Add a program").strong());
        ui.horizontal(|ui| {
            ComboBox::from_label("Running programs").selected_text("Pick one...").show_ui(ui, |ui| {
                for n in &app.proc_list {
                    if ui.selectable_label(false, n.as_str()).clicked() { app.new_exe = n.clone(); }
                }
            });
            if ui.small_button("Refresh").clicked() { app.proc_list = App::scan_procs(); }
        });
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut app.new_exe).desired_width(200.0).hint_text("or type: valorant.exe"));
            if ui.button("Add program").clicked() {
                let mut exe = app.new_exe.trim().to_string();
                if !exe.is_empty() && !exe.contains('.') { exe.push_str(".exe"); }
                if exe.is_empty() {
                    app.status = Some((false, "Enter or pick a program first.".into()));
                } else if a.rules.iter().any(|r| r.exe.eq_ignore_ascii_case(&exe)) {
                    app.status = Some((false, format!("{exe} is already in the list.")));
                } else {
                    a.rules.push(Rule { enabled: true, exe: exe.clone(), crosshair: app.cfg.clone() });
                    app.new_exe.clear();
                    app.status = Some((true, format!("Added {exe} with your current crosshair. Pick another preset in the list if you like.")));
                }
            }
        });
        ui.weak("Tip: the program must be running to appear in the picker. You can also type the .exe name from Task Manager.");
    });
}
