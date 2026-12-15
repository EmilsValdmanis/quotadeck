use std::borrow::Cow;
use std::sync::Arc;

use base64::Engine;
use time::OffsetDateTime;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

mod canvas;
#[cfg(test)]
mod tests;
mod text;
mod timing;

use self::canvas::{Canvas, Color};
use self::text::Font;
use self::timing::{Countdown, Timing, WindowTime};
use crate::usage::{LimitWindow, ResetCredits, UsageSnapshot};

const SIZE: i32 = 144;
const FOOTER_TEXT_Y: i32 = 116;
const VALUE_FONT: Font = Font::basic(2);
const COMPACT_VALUE_FONT: Font = Font::compact(2, 1);
const MARGIN: i32 = 14;
const FOOTER_ICON_Y: i32 = FOOTER_TEXT_Y - 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TileView {
    Unconfigured,
    Loading {
        label: Arc<str>,
    },
    Limits {
        label: Arc<str>,
        snapshot: Arc<UsageSnapshot>,
        codex_credits: bool,
        freshness: Freshness,
    },
    Error {
        label: Arc<str>,
        message: &'static str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    Ready,
    Refreshing,
    Stale,
}

/// Keep the inputs and encoded image for one visible key.
#[derive(Default)]
pub struct TileImage {
    previous: Option<(TileView, Timing)>,
    uri: String,
}

impl TileImage {
    pub fn render(&mut self, view: &TileView) -> Result<&str, png::EncodingError> {
        self.render_at(view, OffsetDateTime::now_utc().unix_timestamp())
    }

    fn render_at(&mut self, view: &TileView, now: i64) -> Result<&str, png::EncodingError> {
        let timing = Timing::at(view, now);
        if let Some((previous, time)) = &self.previous
            && previous == view
            && *time == timing
        {
            return Ok(&self.uri);
        }

        let png = draw_tile(view, &timing).encode_png()?;
        self.uri.clear();
        self.uri.push_str("data:image/png;base64,");
        base64::engine::general_purpose::STANDARD.encode_string(png, &mut self.uri);
        self.previous = Some((view.clone(), timing));
        Ok(&self.uri)
    }
}

fn draw_tile(view: &TileView, timing: &Timing) -> Canvas {
    let mut canvas = Canvas::new();
    let label = match view {
        TileView::Unconfigured => "QD",
        TileView::Loading { label }
        | TileView::Limits { label, .. }
        | TileView::Error { label, .. } => label,
    };
    draw_header(&mut canvas, label);

    match view {
        TileView::Unconfigured => {
            draw_centered(&mut canvas, "SET UP", 62, 2, Color::Heading);
            draw_centered(&mut canvas, "SELECT HOME", 91, 1, Color::Muted);
        }
        TileView::Loading { .. } => {
            draw_centered(&mut canvas, "LOADING", 65, 2, Color::Heading);
            draw_centered(&mut canvas, "...", 96, 2, Color::Blue);
        }
        TileView::Error { message, .. } => {
            draw_centered(&mut canvas, "!", 52, 4, Color::Red);
            draw_centered(
                &mut canvas,
                &message.to_ascii_uppercase(),
                106,
                1,
                Color::Heading,
            );
        }
        TileView::Limits {
            snapshot,
            codex_credits,
            freshness,
            ..
        } => {
            let Timing {
                page,
                pages,
                windows,
                expiry,
            } = timing;
            match &snapshot.windows[page * 2..] {
                [] => draw_centered(&mut canvas, "NO LIMITS", 62, 2, Color::Muted),
                [only] => draw_window(&mut canvas, only, 45, windows[0]),
                [first, second, ..] => {
                    draw_window(&mut canvas, first, 27, windows[0]);
                    draw_window(&mut canvas, second, 70, windows[1]);
                }
            }
            if *codex_credits {
                draw_reset_credits(&mut canvas, snapshot.reset_credits.as_ref(), *expiry);
            } else if *pages > 1 {
                draw_centered(
                    &mut canvas,
                    &format!("{} / {}", page + 1, pages),
                    FOOTER_TEXT_Y,
                    1,
                    Color::Label,
                );
            }

            let indicator = match freshness {
                Freshness::Ready => None,
                Freshness::Refreshing => Some(Color::Blue),
                Freshness::Stale => Some(Color::Amber),
            };
            if let Some(indicator) = indicator {
                canvas.rect(132, 10, 4, 4, indicator);
            }
        }
    }

    canvas
}

fn draw_reset_credits(
    canvas: &mut Canvas,
    credits: Option<&ResetCredits>,
    expiry: Option<(Countdown, Color)>,
) {
    let (count, count_color) = match credits {
        Some(credits) => (
            credits.available_count.to_string(),
            if credits.available_count > 0 {
                Color::Blue
            } else {
                Color::Muted
            },
        ),
        None => ("--".to_owned(), Color::Muted),
    };
    draw_reset_icon(canvas, MARGIN, FOOTER_ICON_Y, count_color);
    COMPACT_VALUE_FONT.draw(canvas, &count, MARGIN + 19, FOOTER_TEXT_Y, count_color);

    if let Some((countdown, color)) = expiry {
        draw_right_value(canvas, &countdown.label(), FOOTER_TEXT_Y, color);
    }
}

fn draw_reset_icon(canvas: &mut Canvas, x: i32, y: i32, icon_color: Color) {
    const ICON: [u16; 16] = [
        0b0000000000000000,
        0b0001001111100000,
        0b0011111111111000,
        0b0011110000111100,
        0b0011111000001100,
        0b0111110000000110,
        0b0110000000000110,
        0b0000000000000110,
        0b0000000000000110,
        0b0011000000000110,
        0b0011000000000110,
        0b0001100000001110,
        0b0001110000011100,
        0b0000111111111000,
        0b0000011111100000,
        0b0000000000000000,
    ];
    canvas.bitmap(&ICON.map(u16::reverse_bits), x, y, 1, icon_color);
}

fn draw_header(canvas: &mut Canvas, label: &str) {
    const HEADER_FONT: Font = Font::compact(2, 3);
    let normalized = normalize_header_label(label);
    let label = truncate_with_ellipsis(&normalized, 10);
    HEADER_FONT.draw(
        canvas,
        &label,
        (SIZE - HEADER_FONT.width(&label)) / 2,
        8,
        Color::Heading,
    );
}

fn normalize_header_label(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_uppercase)
        .nfkd()
        .filter(|character| !is_combining_mark(*character))
        .map(|character| match character {
            'A'..='Z' | '0'..='9' | '-' | '_' | '.' | ' ' => character,
            character if character.is_whitespace() => ' ',
            'Æ' | 'Ǣ' | 'Ǽ' => 'A',
            'Ð' | 'Đ' => 'D',
            'Ł' => 'L',
            'Ø' | 'Œ' => 'O',
            'Þ' => 'T',
            _ => '?',
        })
        .collect()
}

fn draw_window(canvas: &mut Canvas, window: &LimitWindow, y: i32, time: WindowTime) {
    let accent = quota_color(window.remaining_percent);
    draw_window_values(
        canvas,
        &window
            .name
            .as_deref()
            .map(normalize_header_label)
            .unwrap_or_else(|| window.label()),
        &format!("{}%", window.remaining_percent),
        y,
    );
    const BAR_LENGTH: i32 = SIZE - 2 * MARGIN;
    let time_left = time.marker;
    let (bar_y, height) = if time_left.is_some() {
        (y + 19, 4)
    } else {
        (y + 18, 7)
    };
    canvas.rect(MARGIN, bar_y, BAR_LENGTH, height, Color::Track);
    let width = BAR_LENGTH * i32::from(window.remaining_percent) / 100;
    canvas.rect(MARGIN, bar_y, width, height, accent);
    if let Some(percent) = time_left {
        let center = (BAR_LENGTH * i32::from(percent) + 50) / 100;
        let x = MARGIN + (center - 1).clamp(0, BAR_LENGTH - 2);
        canvas.rect(x, bar_y - 3, 2, 10, Color::Bright);
    }

    let reset_y = y + 27;
    let reset_time = time
        .reset
        .map(Countdown::label)
        .unwrap_or_else(|| "--".to_owned());
    COMPACT_VALUE_FONT.draw(canvas, "IN", MARGIN, reset_y, Color::Muted);
    draw_right_value(canvas, &reset_time, reset_y, Color::Countdown);
}

fn draw_right_value(canvas: &mut Canvas, value: &str, y: i32, color: Color) {
    let x = SIZE - MARGIN - COMPACT_VALUE_FONT.width(value);
    COMPACT_VALUE_FONT.draw(canvas, value, x, y, color);
}

fn draw_window_values(canvas: &mut Canvas, label: &str, percentage: &str, y: i32) {
    let available = SIZE - 2 * MARGIN - 6;
    let fits = |font: Font| font.width(label) + VALUE_FONT.width(percentage) <= available;
    let standard = (VALUE_FONT, y);
    let compact = (COMPACT_VALUE_FONT, y + 1);
    let ((label_font, label_y), (percentage_font, percentage_y)) = if fits(VALUE_FONT) {
        (standard, standard)
    } else if fits(COMPACT_VALUE_FONT) {
        (compact, standard)
    } else {
        (compact, compact)
    };
    let percentage_width = percentage_font.width(percentage);
    let label = truncate_with_ellipsis(
        label,
        label_font.capacity(available - percentage_width).max(1),
    );
    label_font.draw(canvas, &label, MARGIN, label_y, Color::Label);
    percentage_font.draw(
        canvas,
        percentage,
        SIZE - MARGIN - percentage_width,
        percentage_y,
        Color::Bright,
    );
}

fn quota_color(remaining: u8) -> Color {
    match remaining {
        50..=100 => Color::Green,
        20..=49 => Color::Amber,
        _ => Color::Red,
    }
}

fn truncate_with_ellipsis(value: &str, max_characters: usize) -> Cow<'_, str> {
    if value.chars().count() <= max_characters {
        return value.into();
    }
    if max_characters <= 3 {
        return ".".repeat(max_characters).into();
    }

    let prefix = value.chars().take(max_characters - 3).collect::<String>();
    format!("{}...", prefix.trim_end()).into()
}

fn draw_centered(canvas: &mut Canvas, text: &str, y: i32, scale: i32, text_color: Color) {
    let font = Font::basic(scale);
    font.draw(
        canvas,
        text,
        ((SIZE - font.width(text)) / 2).max(6),
        y,
        text_color,
    );
}
