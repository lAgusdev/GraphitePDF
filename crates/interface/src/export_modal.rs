use std::path::PathBuf;

use graphite_core::{ExportItem, FolderEntry, RecentEntry};
use platform::{Color, Painter, Rect, TextAlign};

use crate::{
    icons::{Icon, draw_icon_sized, draw_soft_shadow},
    theme::Theme,
};

#[derive(Debug, Clone)]
struct ModalNotebook {
    path: PathBuf,
    title: String,
    selected: bool,
}

#[derive(Debug, Clone)]
struct ModalFolderGroup {
    /// Ruta completa de carpetas (vacía = cuadernos sin carpeta asignada).
    folder_path: Vec<String>,
    display_name: String,
    expanded: bool,
    notebooks: Vec<ModalNotebook>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Folder(usize),
    Notebook(usize, usize),
}

pub enum ExportModalAction {
    None,
    Redraw,
    Close,
    Confirm(Vec<ExportItem>),
}

/// Modal flotante estilo explorador de archivos para elegir qué cuadernos exportar a `.zip`.
pub struct ExportModal {
    pub open: bool,
    groups: Vec<ModalFolderGroup>,
    scroll_offset: usize,
}

impl ExportModal {
    pub fn new() -> Self {
        Self {
            open: false,
            groups: Vec::new(),
            scroll_offset: 0,
        }
    }

    pub fn open_with(&mut self, folders: &[FolderEntry], notebooks: &[RecentEntry]) {
        self.groups.clear();
        self.scroll_offset = 0;

        // Ruta completa de cada carpeta para recrear la jerarquía al importar
        let path_of = |id: i64| {
            let mut segs = Vec::new();
            let mut cur = Some(id);
            let mut guard = 0;
            while let Some(fid) = cur {
                guard += 1;
                let Some(f) = folders.iter().find(|f| f.id == fid) else { break };
                segs.push(f.name.clone());
                cur = f.parent_id;
                if guard > 32 {
                    break;
                }
            }
            segs.reverse();
            segs
        };

        for folder in folders {
            let items: Vec<ModalNotebook> = notebooks
                .iter()
                .filter(|n| n.folder_id == Some(folder.id))
                .map(|n| ModalNotebook {
                    path: PathBuf::from(&n.path),
                    title: n.title.clone(),
                    selected: true,
                })
                .collect();
            if !items.is_empty() {
                let folder_path = path_of(folder.id);
                self.groups.push(ModalFolderGroup {
                    display_name: folder_path.join(" / "),
                    folder_path,
                    expanded: false,
                    notebooks: items,
                });
            }
        }

        let unfiled: Vec<ModalNotebook> = notebooks
            .iter()
            .filter(|n| n.folder_id.is_none())
            .map(|n| ModalNotebook {
                path: PathBuf::from(&n.path),
                title: n.title.clone(),
                selected: true,
            })
            .collect();
        if !unfiled.is_empty() {
            self.groups.push(ModalFolderGroup {
                folder_path: Vec::new(),
                display_name: "Sin carpeta".to_string(),
                expanded: true,
                notebooks: unfiled,
            });
        }

        self.open = true;
    }

    pub fn rect(&self, win_w: f32, win_h: f32) -> Rect {
        let w = 460.0_f32.min((win_w - 40.0).max(320.0));
        let h = 440.0_f32.min((win_h - 64.0).max(300.0));
        Rect {
            x: (win_w - w) * 0.5,
            y: (win_h - h) * 0.5,
            w,
            h,
        }
    }

    fn select_all_rect(&self, m: Rect) -> Rect {
        Rect { x: m.x + 18.0, y: m.y + 52.0, w: 72.0, h: 26.0 }
    }

    fn select_none_rect(&self, m: Rect) -> Rect {
        Rect { x: m.x + 98.0, y: m.y + 52.0, w: 80.0, h: 26.0 }
    }

    fn list_rect(&self, m: Rect) -> Rect {
        Rect {
            x: m.x + 18.0,
            y: m.y + 88.0,
            w: m.w - 36.0,
            h: m.h - 152.0,
        }
    }

    fn cancel_btn_rect(&self, m: Rect) -> Rect {
        Rect {
            x: m.x + m.w - 224.0,
            y: m.y + m.h - 48.0,
            w: 92.0,
            h: 32.0,
        }
    }

    fn confirm_btn_rect(&self, m: Rect) -> Rect {
        Rect {
            x: m.x + m.w - 124.0,
            y: m.y + m.h - 48.0,
            w: 106.0,
            h: 32.0,
        }
    }

    fn flat_rows(&self) -> Vec<RowKind> {
        let mut rows = Vec::new();
        for (gi, group) in self.groups.iter().enumerate() {
            rows.push(RowKind::Folder(gi));
            if group.expanded {
                for ni in 0..group.notebooks.len() {
                    rows.push(RowKind::Notebook(gi, ni));
                }
            }
        }
        rows
    }

    fn selected_count(&self) -> usize {
        self.groups
            .iter()
            .flat_map(|g| g.notebooks.iter())
            .filter(|n| n.selected)
            .count()
    }

    fn collect_selected(&self) -> Vec<ExportItem> {
        let mut out = Vec::new();
        for group in &self.groups {
            for nb in &group.notebooks {
                if nb.selected {
                    out.push(ExportItem {
                        folder_path: group.folder_path.clone(),
                        path: nb.path.clone(),
                        title: nb.title.clone(),
                    });
                }
            }
        }
        out
    }

    pub fn on_wheel(&mut self, delta: i32, win_w: f32, win_h: f32) -> bool {
        if !self.open {
            return false;
        }
        let m = self.rect(win_w, win_h);
        let lr = self.list_rect(m);
        let max_vis = ((lr.h / 32.0).floor() as usize).max(1);
        let total = self.flat_rows().len();
        let max_scroll = total.saturating_sub(max_vis);
        let next = if delta < 0 {
            (self.scroll_offset + 1).min(max_scroll)
        } else {
            self.scroll_offset.saturating_sub(1)
        };
        if next != self.scroll_offset {
            self.scroll_offset = next;
            return true;
        }
        false
    }

    pub fn on_click(&mut self, win_w: f32, win_h: f32, x: f32, y: f32) -> ExportModalAction {
        if !self.open {
            return ExportModalAction::None;
        }
        let m = self.rect(win_w, win_h);
        if !m.contains(x, y) {
            self.open = false;
            return ExportModalAction::Close;
        }

        if self.select_all_rect(m).contains(x, y) {
            for g in &mut self.groups {
                for nb in &mut g.notebooks {
                    nb.selected = true;
                }
            }
            return ExportModalAction::Redraw;
        }

        if self.select_none_rect(m).contains(x, y) {
            for g in &mut self.groups {
                for nb in &mut g.notebooks {
                    nb.selected = false;
                }
            }
            return ExportModalAction::Redraw;
        }

        if self.cancel_btn_rect(m).contains(x, y) {
            self.open = false;
            return ExportModalAction::Close;
        }

        if self.confirm_btn_rect(m).contains(x, y) {
            let items = self.collect_selected();
            if items.is_empty() {
                return ExportModalAction::Redraw;
            }
            self.open = false;
            return ExportModalAction::Confirm(items);
        }

        let lr = self.list_rect(m);
        if lr.contains(x, y) {
            let rows = self.flat_rows();
            let row_h = 32.0;
            let slot = ((y - lr.y) / row_h).floor() as usize;
            if let Some(&kind) = rows.get(self.scroll_offset + slot) {
                match kind {
                    RowKind::Folder(gi) => {
                        // Zona izquierda (flecha ▸/▾) expande/colapsa; checkbox o resto selecciona toda la carpeta
                        let checkbox_x = lr.x + 28.0;
                        if x < checkbox_x {
                            self.groups[gi].expanded = !self.groups[gi].expanded;
                        } else if x <= checkbox_x + 24.0 {
                            let all_sel = self.groups[gi].notebooks.iter().all(|n| n.selected);
                            for nb in &mut self.groups[gi].notebooks {
                                nb.selected = !all_sel;
                            }
                        } else {
                            self.groups[gi].expanded = !self.groups[gi].expanded;
                        }
                        return ExportModalAction::Redraw;
                    }
                    RowKind::Notebook(gi, ni) => {
                        self.groups[gi].notebooks[ni].selected =
                            !self.groups[gi].notebooks[ni].selected;
                        return ExportModalAction::Redraw;
                    }
                }
            }
        }

        ExportModalAction::None
    }

    pub fn draw(&self, painter: &Painter, win_w: f32, win_h: f32, t: Theme) {
        if !self.open {
            return;
        }

        // Fondo semitransparente detrás de la modal
        painter.fill_rect(
            Rect { x: 0.0, y: 0.0, w: win_w, h: win_h },
            Color::from_hex_alpha(0x000000, 0.48),
        );

        let m = self.rect(win_w, win_h);
        draw_soft_shadow(painter, m, 14.0, t.is_dark);
        painter.fill_rounded_rect(m, 14.0, t.pill_bg);
        painter.stroke_rounded_rect(m, 14.0, t.border, 1.2);

        // Título
        painter.draw_text(
            "Exportar cuadernos",
            Rect { x: m.x + 18.0, y: m.y + 14.0, w: m.w - 36.0, h: 28.0 },
            16.0,
            true,
            TextAlign::Left,
            t.text_primary,
        );

        // Botones rápidos: Todos / Ninguno
        let all_r = self.select_all_rect(m);
        painter.fill_rounded_rect(all_r, 7.0, t.card_bg);
        painter.stroke_rounded_rect(all_r, 7.0, t.border, 1.0);
        painter.draw_text("Todos", all_r, 12.0, false, TextAlign::Center, t.text_primary);

        let none_r = self.select_none_rect(m);
        painter.fill_rounded_rect(none_r, 7.0, t.card_bg);
        painter.stroke_rounded_rect(none_r, 7.0, t.border, 1.0);
        painter.draw_text("Ninguno", none_r, 12.0, false, TextAlign::Center, t.text_muted);

        // Contenedor de lista exploradora
        let lr = self.list_rect(m);
        painter.fill_rounded_rect(lr, 10.0, t.strip_bg);
        painter.stroke_rounded_rect(lr, 10.0, t.border, 1.0);

        let rows = self.flat_rows();
        if rows.is_empty() {
            painter.draw_text(
                "Todavía no hay cuadernos guardados para exportar.",
                Rect { x: lr.x + 16.0, y: lr.y + 16.0, w: lr.w - 32.0, h: 32.0 },
                12.5,
                false,
                TextAlign::Left,
                t.text_muted,
            );
        } else {
            let row_h = 32.0;
            let max_vis = ((lr.h / row_h).floor() as usize).max(1);
            for (slot, &kind) in rows
                .iter()
                .skip(self.scroll_offset)
                .take(max_vis)
                .enumerate()
            {
                let ry = lr.y + (slot as f32) * row_h;
                match kind {
                    RowKind::Folder(gi) => {
                        let g = &self.groups[gi];
                        let sel_in = g.notebooks.iter().filter(|n| n.selected).count();
                        let total_in = g.notebooks.len();
                        let all_sel = sel_in == total_in && total_in > 0;
                        let some_sel = sel_in > 0 && !all_sel;

                        // Flecha expandir/colapsar
                        let arrow = if g.expanded { "▾" } else { "▸" };
                        painter.draw_text(
                            arrow,
                            Rect { x: lr.x + 6.0, y: ry, w: 20.0, h: row_h },
                            12.0,
                            false,
                            TextAlign::Center,
                            t.text_muted,
                        );

                        // Checkbox de carpeta
                        let cb = Rect { x: lr.x + 30.0, y: ry + 7.0, w: 18.0, h: 18.0 };
                        draw_checkbox(painter, cb, all_sel, some_sel, t);

                        // Nombre de carpeta
                        painter.draw_text(
                            &g.display_name,
                            Rect { x: lr.x + 56.0, y: ry, w: lr.w - 118.0, h: row_h },
                            13.0,
                            true,
                            TextAlign::Left,
                            t.text_primary,
                        );

                        // Contador de seleccionados en esta carpeta
                        let count_label = format!("{sel_in}/{total_in}");
                        painter.draw_text(
                            &count_label,
                            Rect { x: lr.x + lr.w - 58.0, y: ry, w: 48.0, h: row_h },
                            11.5,
                            false,
                            TextAlign::Center,
                            t.text_muted,
                        );
                    }
                    RowKind::Notebook(gi, ni) => {
                        let nb = &self.groups[gi].notebooks[ni];
                        let cb = Rect { x: lr.x + 52.0, y: ry + 7.0, w: 18.0, h: 18.0 };
                        draw_checkbox(painter, cb, nb.selected, false, t);

                        painter.draw_text(
                            &nb.title,
                            Rect { x: lr.x + 78.0, y: ry, w: lr.w - 92.0, h: row_h },
                            12.5,
                            false,
                            TextAlign::Left,
                            t.text_primary,
                        );
                    }
                }
            }
        }

        // Pie: contador + Cancelar + Exportar .zip
        let sel_total = self.selected_count();
        let footer_label = if sel_total == 1 {
            "1 cuaderno seleccionado".to_string()
        } else {
            format!("{sel_total} cuadernos seleccionados")
        };
        painter.draw_text(
            &footer_label,
            Rect { x: m.x + 18.0, y: m.y + m.h - 48.0, w: 200.0, h: 32.0 },
            12.0,
            false,
            TextAlign::Left,
            t.text_muted,
        );

        let cancel_r = self.cancel_btn_rect(m);
        painter.fill_rounded_rect(cancel_r, 8.0, t.card_bg);
        painter.stroke_rounded_rect(cancel_r, 8.0, t.border, 1.0);
        painter.draw_text("Cancelar", cancel_r, 12.0, false, TextAlign::Center, t.text_primary);

        let confirm_r = self.confirm_btn_rect(m);
        let confirm_bg = if sel_total > 0 {
            t.btn_active
        } else {
            t.card_bg
        };
        let confirm_fg = if sel_total > 0 {
            Color::from_hex(0xFFFFFF)
        } else {
            t.text_muted
        };
        painter.fill_rounded_rect(confirm_r, 8.0, confirm_bg);
        painter.draw_text("Exportar .zip", confirm_r, 12.0, true, TextAlign::Center, confirm_fg);
    }
}

fn draw_checkbox(painter: &Painter, r: Rect, checked: bool, partial: bool, t: Theme) {
    if checked {
        painter.fill_rounded_rect(r, 4.0, t.btn_active);
        draw_icon_sized(painter, Icon::Check, r, 16.0, Color::from_hex(0xFFFFFF));
    } else if partial {
        painter.fill_rounded_rect(r, 4.0, t.btn_hover);
        painter.stroke_rounded_rect(r, 4.0, t.accent, 1.4);
        draw_icon_sized(painter, Icon::Minus, r, 15.0, t.accent);
    } else {
        painter.fill_rounded_rect(r, 4.0, t.card_bg);
        painter.stroke_rounded_rect(r, 4.0, t.border, 1.2);
    }
}
