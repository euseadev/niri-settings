//! Picker contents: geometry, selection and drawing.
use crate::data::{self, Emoji};
use cairo::{Context, Format, ImageSurface};
use pango::{EllipsizeMode, FontDescription};

pub const COLS: usize = 8;
const ROWS: usize = 6;
const CELL: f64 = 46.0;
const PAD: f64 = 12.0;
/// Transparent strip above and below, so the panel does not touch the text line.
const GAP: f64 = 6.0;
const SEARCH_H: f64 = 40.0;
const GRID_Y: f64 = GAP + PAD + SEARCH_H + 8.0;
const FOOT_H: f64 = 36.0;
pub const W: i32 = (2.0 * PAD + COLS as f64 * CELL) as i32;
pub const H: i32 = (GRID_Y + ROWS as f64 * CELL + FOOT_H + GAP) as i32;

pub struct Ui {
    pub all: Vec<Emoji>,
    pub recent: Vec<String>,
    pub query: String,
    hits: Vec<usize>,
    sel: usize,
    top: usize,
}

impl Ui {
    pub fn new(query: String) -> Self {
        let mut ui =
            Ui { all: data::load(), recent: data::load_recent(), query, hits: vec![], sel: 0, top: 0 };
        ui.refilter();
        ui
    }
    pub fn refilter(&mut self) {
        self.hits = data::search(&self.all, &self.recent, &self.query);
        self.sel = 0;
        self.top = 0;
    }
    pub fn selected(&self) -> Option<&'static str> {
        self.hits.get(self.sel).map(|&i| self.all[i].ch)
    }
    pub fn step(&mut self, d: isize) {
        if self.hits.is_empty() {
            return;
        }
        let n = self.sel as isize + d;
        // Vertical moves off the grid stay put, except down into a short last row.
        if n < 0 {
            return;
        }
        let last = self.hits.len() - 1;
        if n as usize > last && self.sel / COLS == last / COLS {
            return;
        }
        self.sel = (n as usize).min(last);
        let row = self.sel / COLS;
        self.top = self.top.clamp((row + 1).saturating_sub(ROWS), row);
    }
    pub fn scroll(&mut self, rows: isize) {
        let max = self.hits.len().div_ceil(COLS).saturating_sub(ROWS);
        self.top = (self.top as isize + rows).clamp(0, max as isize) as usize;
        let col = self.sel % COLS;
        let row = (self.sel / COLS).clamp(self.top, self.top + ROWS - 1);
        self.sel = (row * COLS + col).min(self.hits.len().saturating_sub(1));
    }
    fn cell_at(&self, x: f64, y: f64) -> Option<usize> {
        let (cx, cy) = ((x - PAD) / CELL, (y - GRID_Y) / CELL);
        if cx < 0.0 || cy < 0.0 || cx >= COLS as f64 || cy >= ROWS as f64 {
            return None;
        }
        let i = (self.top + cy as usize) * COLS + cx as usize;
        (i < self.hits.len()).then_some(i)
    }
    /// Select the cell under the pointer; returns whether there is one.
    pub fn hover(&mut self, x: f64, y: f64) -> bool {
        match self.cell_at(x, y) {
            Some(i) => {
                self.sel = i;
                true
            }
            None => false,
        }
    }

    pub fn draw(&self, scale: f64) -> (Vec<u8>, i32, i32) {
        let (pw, ph) = ((W as f64 * scale).round() as i32, (H as f64 * scale).round() as i32);
        let mut surf = ImageSurface::create(Format::ARgb32, pw, ph).unwrap();
        {
            let cr = Context::new(&surf).unwrap();
            cr.scale(pw as f64 / W as f64, ph as f64 / H as f64);
            self.paint(&cr, 1.0 / scale);
        }
        surf.flush();
        assert_eq!(surf.stride(), pw * 4);
        let bytes = surf.data().unwrap().to_vec();
        (bytes, pw, ph)
    }

    fn paint(&self, cr: &Context, px: f64) {
        let (w, h) = (W as f64, H as f64);
        rounded(cr, px / 2.0, GAP, w - px, h - 2.0 * GAP, 14.0);
        cr.set_source_rgba(0.075, 0.075, 0.08, 0.97);
        cr.fill_preserve().unwrap();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.28);
        cr.set_line_width(px);
        cr.stroke().unwrap();

        rounded(cr, PAD, GAP + PAD, w - 2.0 * PAD, SEARCH_H, 8.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.09);
        cr.fill().unwrap();
        let ty = GAP + PAD + SEARCH_H / 2.0;
        let (tx, tw) = (PAD + 12.0, w - 2.0 * PAD - 24.0);
        let end = if self.query.is_empty() {
            text(cr, "Emoji ara", 16.0, tx + 4.0, ty, tw, 0.55, EllipsizeMode::End);
            tx
        } else {
            tx + text(cr, &self.query, 16.0, tx, ty, tw, 1.0, EllipsizeMode::Start) + 1.0
        };
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.rectangle(end, ty - 10.0, 1.5, 20.0);
        cr.fill().unwrap();

        for (n, &i) in self.hits.iter().enumerate().skip(self.top * COLS).take(ROWS * COLS) {
            let x = PAD + (n % COLS) as f64 * CELL;
            let y = GRID_Y + (n / COLS - self.top) as f64 * CELL;
            if n == self.sel {
                rounded(cr, x + 1.0, y + 1.0, CELL - 2.0, CELL - 2.0, 8.0);
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.2);
                cr.fill().unwrap();
            }
            let l = layout(cr, self.all[i].ch, "Noto Color Emoji", 27.0);
            let (lw, lh) = l.pixel_size();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.move_to(x + (CELL - lw as f64) / 2.0, y + (CELL - lh as f64) / 2.0);
            pangocairo::functions::show_layout(cr, &l);
        }

        let rows = self.hits.len().div_ceil(COLS);
        if rows > ROWS {
            let track = ROWS as f64 * CELL;
            let len = (track * ROWS as f64 / rows as f64).max(24.0);
            let y = GRID_Y + (track - len) * self.top as f64 / (rows - ROWS) as f64;
            rounded(cr, w - 8.0, y, 4.0, len, 2.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.3);
            cr.fill().unwrap();
        }

        let label = self.hits.get(self.sel).map_or("Sonuç yok", |&i| self.all[i].name);
        let fy = GRID_Y + ROWS as f64 * CELL + FOOT_H / 2.0;
        text(cr, label, 14.0, PAD + 6.0, fy, w - 2.0 * PAD - 12.0, 0.75, EllipsizeMode::End);
    }
}

fn layout(cr: &Context, s: &str, family: &str, size: f64) -> pango::Layout {
    let l = pangocairo::functions::create_layout(cr);
    let mut f = FontDescription::new();
    f.set_family(family);
    f.set_absolute_size(size * pango::SCALE as f64);
    l.set_font_description(Some(&f));
    l.set_text(s);
    l
}

/// Draw one line centred on `y`; returns its width.
#[allow(clippy::too_many_arguments)]
fn text(cr: &Context, s: &str, size: f64, x: f64, y: f64, max: f64, a: f64, e: EllipsizeMode) -> f64 {
    let l = layout(cr, s, "Noto Sans", size);
    l.set_single_paragraph_mode(true);
    if l.pixel_size().0 as f64 > max {
        l.set_width((max * pango::SCALE as f64) as i32);
        l.set_ellipsize(e);
    }
    let (w, h) = l.pixel_size();
    cr.set_source_rgba(1.0, 1.0, 1.0, a);
    cr.move_to(x, y - h as f64 / 2.0);
    pangocairo::functions::show_layout(cr, &l);
    w as f64
}

fn rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::FRAC_PI_2 as Q;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -Q, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, Q);
    cr.arc(x + r, y + h - r, r, Q, 2.0 * Q);
    cr.arc(x + r, y + r, r, 2.0 * Q, 3.0 * Q);
    cr.close_path();
}
