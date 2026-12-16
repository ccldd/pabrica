//! Pure screen logic: colours, styled spans per row, selection, grid size and replies to
//! terminal queries. No GPUI windows here, so it is all unit-tested.

use gpui::{Hsla, Pixels, rgb};
use pabrica_core::{PtySize, TerminalColors};

use crate::theme::hsla;

/// Lines kept above the screen. The spec asks for at least 5,000.
pub const SCROLLBACK: usize = 10_000;

/// The colours the grid paints with.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub fg: Hsla,
    pub bg: Hsla,
    pub ansi: [Hsla; 16],
}

impl Palette {
    /// `colors` from the theme, with `fallback` for anything missing or unparsable.
    pub fn new(colors: &TerminalColors, fallback: &TerminalColors) -> Self {
        let pick = |c: Option<&pabrica_core::Color>, f: Option<&pabrica_core::Color>| {
            c.and_then(hsla)
                .or_else(|| f.and_then(hsla))
                .unwrap_or_default()
        };
        Self {
            fg: pick(Some(&colors.foreground), Some(&fallback.foreground)),
            bg: pick(Some(&colors.background), Some(&fallback.background)),
            ansi: std::array::from_fn(|i| pick(colors.ansi.get(i), fallback.ansi.get(i))),
        }
    }

    /// An xterm colour: 16 themed, a 6x6x6 cube, then 24 greys.
    pub fn indexed(&self, i: u8) -> Hsla {
        const LEVELS: [u32; 6] = [0, 95, 135, 175, 215, 255];
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let n = u32::from(i - 16);
                let (r, g, b) = (
                    LEVELS[(n / 36) as usize],
                    LEVELS[(n / 6 % 6) as usize],
                    LEVELS[(n % 6) as usize],
                );
                rgb((r << 16) | (g << 8) | b).into()
            }
            _ => {
                let v = 8 + 10 * u32::from(i - 232);
                rgb((v << 16) | (v << 8) | v).into()
            }
        }
    }

    fn color(&self, c: vt100::Color, default: Hsla) -> Hsla {
        match c {
            vt100::Color::Default => default,
            vt100::Color::Idx(i) => self.indexed(i),
            vt100::Color::Rgb(r, g, b) => {
                rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into()
            }
        }
    }
}

/// A run of cells in one row that share a style.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub col: u16,
    /// Width in cells; a wide character counts two.
    pub cells: u16,
    pub text: String,
    pub fg: Hsla,
    /// `None` when it is the terminal background.
    pub bg: Option<Hsla>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

impl Span {
    fn same_style(&self, other: &Span) -> bool {
        self.fg == other.fg
            && self.bg == other.bg
            && self.bold == other.bold
            && self.italic == other.italic
            && self.underline == other.underline
    }
}

/// A selection in visible-screen cells, from where the drag started to where it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (u16, u16),
    pub head: (u16, u16),
}

impl Selection {
    /// Start and end in reading order.
    pub fn ordered(&self) -> ((u16, u16), (u16, u16)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn contains(&self, row: u16, col: u16) -> bool {
        let (start, end) = self.ordered();
        (row, col) >= start && (row, col) <= end
    }

    /// The selected text of `screen`, rows joined by newlines.
    pub fn text(&self, screen: &vt100::Screen) -> String {
        let (start, end) = self.ordered();
        screen.contents_between(start.0, start.1, end.0, end.1.saturating_add(1))
    }
}

/// What to draw: styled spans per visible row. `cursor` is drawn as a block (inverse) cell.
pub fn rows(
    screen: &vt100::Screen,
    pal: &Palette,
    cursor: Option<(u16, u16)>,
    selection: Option<&Selection>,
) -> Vec<Vec<Span>> {
    let (nrows, ncols) = screen.size();
    let (nrows, ncols) = (nrows.get(), ncols.get());
    (0..nrows)
        .map(|r| {
            let mut spans: Vec<Span> = Vec::new();
            for c in 0..ncols {
                let Some(cell) = screen.cell(r, c) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut fg = pal.color(cell.fgcolor(), pal.fg);
                let mut bg = pal.color(cell.bgcolor(), pal.bg);
                let flip = cell.inverse()
                    ^ selection.is_some_and(|s| s.contains(r, c))
                    ^ (cursor == Some((r, c)));
                if flip {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.dim() {
                    fg.a *= 0.6;
                }
                let text = if cell.has_contents() {
                    cell.contents().to_string()
                } else {
                    " ".to_string()
                };
                let span = Span {
                    col: c,
                    cells: if cell.is_wide() { 2 } else { 1 },
                    text,
                    fg,
                    bg: (bg != pal.bg).then_some(bg),
                    bold: cell.bold(),
                    italic: cell.italic(),
                    underline: cell.underline(),
                };
                match spans.last_mut() {
                    Some(last) if last.same_style(&span) && last.col + last.cells == c => {
                        last.text.push_str(&span.text);
                        last.cells += span.cells;
                    }
                    _ => spans.push(span),
                }
            }
            // Trailing plain blanks draw nothing.
            if let Some(last) = spans.last_mut()
                && last.bg.is_none()
                && !last.underline
            {
                let kept = last.text.trim_end_matches(' ').len();
                last.cells -= (last.text.len() - kept) as u16;
                last.text.truncate(kept);
                if kept == 0 {
                    spans.pop();
                }
            }
            spans
        })
        .collect()
}

/// How many rows and columns fit in `width` x `height`.
pub fn grid_size(
    width: Pixels,
    height: Pixels,
    cell_width: Pixels,
    line_height: Pixels,
) -> PtySize {
    let fit = |len: Pixels, unit: Pixels| {
        if unit <= Pixels::ZERO {
            1
        } else {
            ((len / unit).floor() as u16).max(1)
        }
    };
    PtySize {
        rows: fit(height, line_height),
        cols: fit(width, cell_width),
    }
}

/// Collects answers to the queries a program sends the terminal, such as ConPTY's cursor
/// position request at start-up, which blocks all output until answered.
#[derive(Default)]
pub struct Replies(pub Vec<u8>);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, c, first) {
            (None, 'n', 6) => {
                let (row, col) = screen.cursor_position();
                self.0
                    .extend(format!("\x1b[{};{}R", row + 1, col + 1).into_bytes());
            }
            (None, 'n', 5) => self.0.extend(b"\x1b[0n"),
            // Primary device attributes: a VT100 with advanced video.
            (None, 'c', 0) => self.0.extend(b"\x1b[?1;2c"),
            _ => {}
        }
    }
}

pub fn new_parser(size: PtySize) -> vt100::Parser<Replies> {
    vt100::Parser::new_with_callbacks(nz(size.rows), nz(size.cols), SCROLLBACK, Replies::default())
}

pub fn nz(n: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    fn pal() -> Palette {
        let t = crate::theme::builtin(pabrica_core::Appearance::Dark).terminal;
        Palette::new(&t, &t)
    }

    fn parser(rows: u16, cols: u16, input: &[u8]) -> vt100::Parser<Replies> {
        let mut p = new_parser(PtySize { rows, cols });
        p.process(input);
        p
    }

    #[test]
    fn palette_falls_back_and_maps_xterm_indices() {
        let fallback = crate::theme::builtin(pabrica_core::Appearance::Dark).terminal;
        let broken = TerminalColors {
            foreground: pabrica_core::Color::from("nonsense"),
            background: fallback.background.clone(),
            ansi: Vec::new(),
        };
        let p = Palette::new(&broken, &fallback);
        assert_eq!(p.fg, hsla(&fallback.foreground).unwrap());
        assert_eq!(p.ansi[1], hsla(&fallback.ansi[1]).unwrap());
        assert_eq!(p.indexed(16), rgb(0x000000).into());
        assert_eq!(p.indexed(231), rgb(0xffffff).into());
        assert_eq!(p.indexed(196), rgb(0xff0000).into());
        assert_eq!(p.indexed(232), rgb(0x080808).into());
    }

    #[test]
    fn spans_group_cells_by_style() {
        let p = pal();
        let par = parser(2, 20, b"ab\x1b[1;31mcd\x1b[0m ef");
        let rows = rows(par.screen(), &p, None, None);
        let row = &rows[0];
        assert_eq!(row.len(), 3);
        assert_eq!((row[0].col, row[0].text.as_str()), (0, "ab"));
        assert_eq!(
            (row[1].col, row[1].text.as_str(), row[1].bold),
            (2, "cd", true)
        );
        assert_eq!(row[1].fg, p.ansi[1]);
        assert_eq!((row[2].col, row[2].text.as_str()), (4, " ef"));
        assert!(rows[1].is_empty());
    }

    #[test]
    fn inverse_cursor_and_selection_swap_colours() {
        let p = pal();
        let par = parser(1, 10, b"\x1b[7mx\x1b[0myz");
        let sel = Selection {
            anchor: (0, 2),
            head: (0, 2),
        };
        let row = &rows(par.screen(), &p, Some((0, 1)), Some(&sel))[0];
        assert_eq!(row[0].bg, Some(p.fg));
        // x (inverse), y (cursor) and z (selected) share one inverted span.
        assert_eq!(row.len(), 1);
        assert_eq!(row[0].text, "xyz");
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let p = pal();
        let par = parser(1, 10, "日x".as_bytes());
        let row = &rows(par.screen(), &p, None, None)[0];
        assert_eq!(row[0].cells, 3);
        assert_eq!(row[0].text, "日x");
    }

    #[test]
    fn selection_text_spans_rows() {
        let par = parser(3, 10, b"hello\r\nworld");
        let sel = Selection {
            anchor: (1, 2),
            head: (0, 1),
        };
        assert_eq!(sel.text(par.screen()), "ello\nwor");
    }

    #[test]
    fn grid_size_fits_whole_cells() {
        let s = grid_size(px(805.), px(250.), px(10.), px(20.));
        assert_eq!(s, PtySize { rows: 12, cols: 80 });
        assert_eq!(
            grid_size(px(0.), px(0.), px(10.), px(20.)),
            PtySize { rows: 1, cols: 1 }
        );
    }

    #[test]
    fn answers_cursor_and_device_queries() {
        let mut par = parser(5, 10, b"\x1b[3;4H\x1b[6n");
        assert_eq!(par.callbacks().0, b"\x1b[3;4R");
        par.callbacks_mut().0.clear();
        par.process(b"\x1b[5n\x1b[c\x1b[>c");
        assert_eq!(par.callbacks().0, b"\x1b[0n\x1b[?1;2c");
    }

    #[test]
    fn scrollback_keeps_old_lines() {
        let mut par = parser(3, 10, b"");
        for i in 0..6000 {
            par.process(format!("{i}\r\n").as_bytes());
        }
        par.screen_mut().set_scrollback(usize::MAX);
        assert!(par.screen().scrollback() >= 5000);
    }
}
