use graphite_core::{PagePaper, PageTemplate};
use platform::{Color, Painter, Rect, TextAlign};

use crate::{icons::draw_soft_shadow, theme::Theme};

const ALL_TEMPLATES: [PageTemplate; 4] = [
    PageTemplate::Blank,
    PageTemplate::Ruled,
    PageTemplate::Grid,
    PageTemplate::Dotted,
];

pub enum TemplateModalAction {
    None,
    Redraw,
    Confirm(PageTemplate, PagePaper),
    Close,
}

/// Modal visual para elegir el diseño predeterminado de hoja (Lisa, Rayada, Cuadriculada)
/// y el color del papel (Oscura o Blanca) con vista previa en vivo.
pub struct TemplateModal {
    pub open: bool,
    pub template: PageTemplate,
    pub paper: PagePaper,
}

impl TemplateModal {
    pub fn new(template: PageTemplate, paper: PagePaper) -> Self {
        Self {
            open: false,
            template,
            paper,
        }
    }

    pub fn open_with(&mut self, template: PageTemplate, paper: PagePaper) {
        self.template = template;
        self.paper = paper;
        self.open = true;
    }

    fn rect(&self, win_w: f32, win_h: f32) -> Rect {
        let w = 464.0_f32.min((win_w - 40.0).max(340.0));
        let h = 368.0;
        Rect {
            x: (win_w - w) * 0.5,
            y: (win_h - h) * 0.5,
            w,
            h,
        }
    }

    fn card_rect(&self, m: Rect, idx: usize) -> Rect {
        let gap = 14.0;
        let n = ALL_TEMPLATES.len() as f32;
        let card_w = (m.w - 40.0 - gap * (n - 1.0)) / n;
        Rect {
            x: m.x + 20.0 + (idx as f32) * (card_w + gap),
            y: m.y + 74.0,
            w: card_w,
            h: 162.0,
        }
    }

    fn paper_dark_rect(&self, m: Rect) -> Rect {
        Rect {
            x: m.x + 20.0,
            y: m.y + 276.0,
            w: 118.0,
            h: 34.0,
        }
    }

    fn paper_light_rect(&self, m: Rect) -> Rect {
        Rect {
            x: m.x + 148.0,
            y: m.y + 276.0,
            w: 118.0,
            h: 34.0,
        }
    }

    fn cancel_btn_rect(&self, m: Rect) -> Rect {
        Rect {
            x: m.x + m.w - 204.0,
            y: m.y + m.h - 50.0,
            w: 88.0,
            h: 34.0,
        }
    }

    fn done_btn_rect(&self, m: Rect) -> Rect {
        Rect {
            x: m.x + m.w - 108.0,
            y: m.y + m.h - 50.0,
            w: 88.0,
            h: 34.0,
        }
    }

    pub fn on_click(&mut self, win_w: f32, win_h: f32, x: f32, y: f32) -> TemplateModalAction {
        if !self.open {
            return TemplateModalAction::None;
        }
        let m = self.rect(win_w, win_h);
        if !m.contains(x, y) || self.cancel_btn_rect(m).contains(x, y) {
            self.open = false;
            return TemplateModalAction::Close;
        }
        if self.done_btn_rect(m).contains(x, y) {
            self.open = false;
            return TemplateModalAction::Confirm(self.template, self.paper);
        }

        for (i, &tpl) in ALL_TEMPLATES.iter().enumerate() {
            if self.card_rect(m, i).contains(x, y) {
                self.template = tpl;
                return TemplateModalAction::Redraw;
            }
        }

        if self.paper_dark_rect(m).contains(x, y) {
            self.paper = PagePaper::Dark;
            return TemplateModalAction::Redraw;
        }

        if self.paper_light_rect(m).contains(x, y) {
            self.paper = PagePaper::Light;
            return TemplateModalAction::Redraw;
        }

        TemplateModalAction::None
    }

    pub fn draw(&self, painter: &Painter, win_w: f32, win_h: f32, t: Theme) {
        if !self.open {
            return;
        }

        painter.fill_rect(
            Rect { x: 0.0, y: 0.0, w: win_w, h: win_h },
            Color::from_hex_alpha(0x000000, 0.48),
        );

        let m = self.rect(win_w, win_h);
        draw_soft_shadow(painter, m, 14.0, t.is_dark);
        painter.fill_rounded_rect(m, 14.0, t.pill_bg);
        painter.stroke_rounded_rect(m, 14.0, t.border, 1.2);

        painter.draw_text(
            "Diseño predeterminado de hojas",
            Rect { x: m.x + 20.0, y: m.y + 16.0, w: m.w - 40.0, h: 26.0 },
            15.5,
            true,
            TextAlign::Left,
            t.text_primary,
        );
        painter.draw_text(
            "Se usa al crear nuevos cuadernos (no cambia los PDFs)",
            Rect { x: m.x + 20.0, y: m.y + 42.0, w: m.w - 40.0, h: 20.0 },
            11.5,
            false,
            TextAlign::Left,
            t.text_muted,
        );

        let paper_bg = paper_bg_color(self.paper);
        let line_col = paper_line_color(self.paper);

        for (i, &tpl) in ALL_TEMPLATES.iter().enumerate() {
            let cr = self.card_rect(m, i);
            let is_sel = self.template == tpl;

            painter.fill_rounded_rect(cr, 10.0, t.card_bg);
            painter.stroke_rounded_rect(
                cr,
                10.0,
                if is_sel { t.accent } else { t.border },
                if is_sel { 2.0 } else { 1.0 },
            );

            // Miniatura de hoja A4 centrada dentro de la tarjeta
            let sheet_w = cr.w - 30.0;
            let sheet_h = 110.0;
            let sheet = Rect {
                x: cr.x + (cr.w - sheet_w) * 0.5,
                y: cr.y + 12.0,
                w: sheet_w,
                h: sheet_h,
            };
            painter.fill_rounded_rect(sheet, 5.0, paper_bg);
            painter.stroke_rounded_rect(sheet, 5.0, t.border, 1.0);

            match tpl {
                PageTemplate::Blank => {}
                PageTemplate::Ruled => {
                    let mut y = sheet.y + 18.0;
                    while y <= sheet.y + sheet.h - 10.0 {
                        painter.draw_line_round(
                            sheet.x + 8.0,
                            y,
                            sheet.x + sheet.w - 8.0,
                            y,
                            1.0,
                            line_col,
                        );
                        y += 12.0;
                    }
                }
                PageTemplate::Grid => {
                    let step = 12.0;
                    let mut x = sheet.x + step;
                    while x <= sheet.x + sheet.w - 6.0 {
                        painter.draw_line_round(
                            x,
                            sheet.y + 6.0,
                            x,
                            sheet.y + sheet.h - 6.0,
                            1.0,
                            line_col,
                        );
                        x += step;
                    }
                    let mut y = sheet.y + step;
                    while y <= sheet.y + sheet.h - 6.0 {
                        painter.draw_line_round(
                            sheet.x + 6.0,
                            y,
                            sheet.x + sheet.w - 6.0,
                            y,
                            1.0,
                            line_col,
                        );
                        y += step;
                    }
                }
                PageTemplate::Dotted => {
                    let dot_col = match self.paper {
                        PagePaper::Dark => Color::from_hex_alpha(0xFFFFFF, 0.52),
                        PagePaper::Light => Color::from_hex_alpha(0x18181B, 0.50),
                    };
                    let step = 11.0;
                    let cols = ((sheet.w - 14.0) / step).floor().max(1.0) as usize;
                    let rows = ((sheet.h - 14.0) / step).floor().max(1.0) as usize;
                    let start_x = sheet.x + (sheet.w - (cols as f32) * step) * 0.5;
                    let start_y = sheet.y + (sheet.h - (rows as f32) * step) * 0.5;
                    for r in 0..=rows {
                        let y = start_y + (r as f32) * step;
                        for c in 0..=cols {
                            let x = start_x + (c as f32) * step;
                            painter.fill_circle(x, y, 1.5, dot_col);
                        }
                    }
                }
            }

            painter.draw_text(
                tpl.label(),
                Rect { x: cr.x + 4.0, y: cr.y + 128.0, w: cr.w - 8.0, h: 26.0 },
                12.5,
                is_sel,
                TextAlign::Center,
                if is_sel { t.accent } else { t.text_primary },
            );
        }

        // Selector de color de hoja (Oscura / Blanca)
        painter.draw_text(
            "Fondo de la hoja",
            Rect { x: m.x + 20.0, y: m.y + 248.0, w: 240.0, h: 22.0 },
            12.0,
            true,
            TextAlign::Left,
            t.text_muted,
        );

        draw_paper_option(
            painter,
            self.paper_dark_rect(m),
            "Oscura",
            paper_bg_color(PagePaper::Dark),
            self.paper == PagePaper::Dark,
            t,
        );
        draw_paper_option(
            painter,
            self.paper_light_rect(m),
            "Blanca",
            paper_bg_color(PagePaper::Light),
            self.paper == PagePaper::Light,
            t,
        );

        let cancel_r = self.cancel_btn_rect(m);
        painter.fill_rounded_rect(cancel_r, 8.0, t.card_bg);
        painter.stroke_rounded_rect(cancel_r, 8.0, t.border, 1.0);
        painter.draw_text(
            "Cancelar",
            cancel_r,
            12.0,
            false,
            TextAlign::Center,
            t.text_primary,
        );

        let done_r = self.done_btn_rect(m);
        painter.fill_rounded_rect(done_r, 8.0, t.btn_active);
        painter.draw_text(
            "Listo",
            done_r,
            12.5,
            true,
            TextAlign::Center,
            Color::from_hex(0xFFFFFF),
        );
    }
}

fn draw_paper_option(
    painter: &Painter,
    r: Rect,
    label: &str,
    swatch: Color,
    selected: bool,
    t: Theme,
) {
    painter.fill_rounded_rect(r, 8.0, t.card_bg);
    painter.stroke_rounded_rect(
        r,
        8.0,
        if selected { t.accent } else { t.border },
        if selected { 1.8 } else { 1.0 },
    );
    let cx = r.x + 18.0;
    let cy = r.y + r.h * 0.5;
    painter.fill_circle(cx, cy, 8.0, swatch);
    painter.stroke_circle(cx, cy, 8.0, t.border, 1.0);
    painter.draw_text(
        label,
        Rect { x: r.x + 34.0, y: r.y, w: r.w - 40.0, h: r.h },
        12.5,
        selected,
        TextAlign::Left,
        t.text_primary,
    );
}

pub fn paper_bg_color(paper: PagePaper) -> Color {
    match paper {
        PagePaper::Dark => Color::from_hex(0x141418),
        PagePaper::Light => Color::from_hex(0xFFFFFF),
    }
}

pub fn paper_line_color(paper: PagePaper) -> Color {
    match paper {
        PagePaper::Dark => Color::from_hex_alpha(0xFFFFFF, 0.13),
        PagePaper::Light => Color::from_hex_alpha(0x18181B, 0.14),
    }
}

pub fn paper_dot_color(paper: PagePaper) -> Color {
    match paper {
        PagePaper::Dark => Color::from_hex_alpha(0xFFFFFF, 0.34),
        PagePaper::Light => Color::from_hex_alpha(0x18181B, 0.34),
    }
}
