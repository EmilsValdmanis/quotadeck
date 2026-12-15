use super::*;

fn render_pixels(view: &TileView, now: i64) -> Canvas {
    draw_tile(view, &Timing::at(view, now))
}

fn window(remaining: u8, duration: u64) -> LimitWindow {
    LimitWindow {
        name: None,
        remaining_percent: remaining,
        duration_minutes: Some(duration),
        resets_at: None,
    }
}

#[test]
fn extra_windows_render_on_the_next_page_and_cycle_back() {
    let view = |third| TileView::Limits {
        label: "Muse".into(),
        snapshot: Arc::new(UsageSnapshot {
            windows: vec![window(99, 300), window(0, 10080), window(third, 43200)],
            reset_credits: None,
        }),
        codex_credits: false,
        freshness: Freshness::Ready,
    };
    let original = view(75);
    let changed = view(10);
    assert_eq!(render_pixels(&original, 0), render_pixels(&changed, 0));
    assert_ne!(render_pixels(&original, 8), render_pixels(&changed, 8));
    let mut image = TileImage::default();
    let first = image.render_at(&original, 0).unwrap().to_owned();
    assert_ne!(image.render_at(&original, 8).unwrap(), first);
    assert_eq!(image.render_at(&original, 16).unwrap(), first);
}

#[test]
fn draws_the_time_marker_independently_of_quota_and_within_the_track() {
    let now = 1_000;
    let tick = Color::Bright;
    for (duration, seconds_left, expected_x) in [
        (Some(300), Some(4_600), Some(43)),
        (Some(10_080), Some(302_400), Some(71)),
        (Some(300), Some(-1), Some(14)),
        (Some(300), Some(20_000), Some(128)),
        (None, Some(300), None),
        (Some(0), Some(300), None),
        (Some(300), None, None),
    ] {
        let mut canvas = Canvas::new();
        let window = LimitWindow {
            duration_minutes: duration,
            resets_at: seconds_left.map(|seconds| now + seconds),
            ..window(60, 300)
        };
        draw_window(&mut canvas, &window, 0, WindowTime::at(&window, now));
        for y in 16..=25 {
            let marked = (0..SIZE)
                .filter(|&x| canvas.has_color(x, y, tick))
                .collect::<Vec<_>>();
            let expected = expected_x.map_or_else(Vec::new, |x| vec![x, x + 1]);
            assert_eq!(marked, expected);
        }
    }
}

#[test]
fn draws_an_unmarked_bar_at_full_height() {
    let mut canvas = Canvas::new();
    let window = window(1, 300);
    let red = Color::Red;
    draw_window(&mut canvas, &window, 0, WindowTime::at(&window, 0));
    for y in 18..25 {
        assert!(canvas.has_color(14, y, red));
    }
}

fn resets(count: u64, expires_at: Option<i64>) -> Option<ResetCredits> {
    Some(ResetCredits {
        available_count: count,
        earliest_expires_at: expires_at,
    })
}

fn tile_states(now: i64) -> [TileView; 6] {
    let window_reset = |remaining, duration, resets_in| LimitWindow {
        resets_at: Some(now + resets_in),
        ..window(remaining, duration)
    };
    [
        TileView::Unconfigured,
        TileView::Loading {
            label: "PERSONAL".into(),
        },
        TileView::Limits {
            label: "CONTEXTIVO".into(),
            codex_credits: true,
            snapshot: Arc::new(UsageSnapshot {
                windows: vec![
                    window_reset(93, 300, 4 * 3_600),
                    window_reset(58, 10_080, 2 * 86_400 + 7 * 3_600),
                ],
                reset_credits: resets(2, Some(now + 3 * 86_400 + 4 * 3_600)),
            }),
            freshness: Freshness::Ready,
        },
        TileView::Limits {
            label: "PLUS".into(),
            codex_credits: true,
            snapshot: Arc::new(UsageSnapshot {
                windows: vec![window_reset(17, 43_800, 18 * 86_400 + 9 * 3_600)],
                reset_credits: resets(0, None),
            }),
            freshness: Freshness::Refreshing,
        },
        TileView::Limits {
            label: "RĪGA ACCOUNT".into(),
            codex_credits: true,
            snapshot: Arc::new(UsageSnapshot {
                windows: vec![window(44, 10_080)],
                reset_credits: None,
            }),
            freshness: Freshness::Stale,
        },
        TileView::Error {
            label: "OITG".into(),
            message: "Offline",
        },
    ]
}

#[test]
#[ignore = "manual release-mode performance measurement"]
fn benchmark_rendering() {
    let states = tile_states(OffsetDateTime::now_utc().unix_timestamp());
    let mut image = TileImage::default();
    let mut cached = states.each_ref().map(|_| TileImage::default());
    benchmark("render + PNG + base64", &states, 200, |_, state| {
        std::hint::black_box(image.render(state).unwrap());
    });
    benchmark("unchanged repaint", &states, 20_000, |index, state| {
        std::hint::black_box(cached[index].render(state).unwrap());
    });
}

fn benchmark(
    name: &str,
    states: &[TileView],
    rounds: usize,
    mut render: impl FnMut(usize, &TileView),
) {
    let mut samples = Vec::new();
    for _ in 0..7 {
        let start = std::time::Instant::now();
        for _ in 0..rounds {
            for (index, state) in states.iter().enumerate() {
                render(index, std::hint::black_box(state));
            }
        }
        samples.push(start.elapsed().as_nanos() / (rounds * states.len()) as u128);
    }
    samples.sort_unstable();
    println!("{name}: {} ns/tile (median of 7 samples)", samples[3]);
}

#[test]
fn renders_all_tile_states_as_144_square_pngs() {
    let now = 1_800_000_000;
    let states = tile_states(now);

    let preview_directory = std::env::var_os("QUOTADECK_RENDER_DIR").map(std::path::PathBuf::from);
    if let Some(directory) = &preview_directory {
        std::fs::create_dir_all(directory).unwrap();
    }

    for (index, state) in states.into_iter().enumerate() {
        let png = render_pixels(&state, now).encode_png().unwrap();
        let mut decoder = png::Decoder::new(std::io::Cursor::new(&png));
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((frame.width, frame.height), (144, 144));
        assert_eq!(frame.color_type, png::ColorType::Rgb);
        assert_eq!(pixels[..3], [12, 15, 19]);
        if let Some(directory) = &preview_directory {
            std::fs::write(directory.join(format!("tile-{index}.png")), png).unwrap();
        }
    }
}

fn header_pixels(label: &str) -> Canvas {
    let mut canvas = Canvas::new();
    draw_header(&mut canvas, label);
    canvas
}

#[test]
fn truncates_and_transliterates_rendered_headers() {
    for (label, expected) in [
        ("CODEX CONTEXTIVO", "CODEX C..."),
        ("Pēteris", "PETERIS"),
        ("Crème Brûl", "CREME BRUL"),
    ] {
        let header = header_pixels(label);
        assert_ne!(header, header_pixels(""));
        assert_eq!(header, header_pixels(expected));
    }
}

fn occupied_bounds(
    canvas: &Canvas,
    ink: Color,
    xs: std::ops::Range<i32>,
    ys: std::ops::Range<i32>,
) -> (i32, i32, i32, i32) {
    let mut bounds = None;
    for y in ys {
        for x in xs.clone() {
            if canvas.has_color(x, y, ink) {
                let (left, top, right, bottom) = bounds.unwrap_or((x, y, x, y));
                bounds = Some((left.min(x), top.min(y), right.max(x), bottom.max(y)));
            }
        }
    }
    bounds.expect("expected visible ink")
}

#[test]
fn keeps_reset_countdowns_readable_beside_the_cue() {
    for resets_at in [
        999 * 86_400 + 23 * 3600,
        23 * 3600 + 59 * 60,
        4 * 3600 + 59 * 60,
    ] {
        let mut canvas = Canvas::new();
        let window = LimitWindow {
            resets_at: Some(resets_at),
            ..window(50, 300)
        };
        draw_window(&mut canvas, &window, 0, WindowTime::at(&window, 0));
        let (_, _, cue_right, _) = occupied_bounds(&canvas, Color::Muted, 0..SIZE, 27..45);
        let (left, top, _, bottom) = occupied_bounds(&canvas, Color::Countdown, 0..SIZE, 27..45);
        assert!(cue_right + 1 < left);
        assert_eq!(bottom - top + 1, 14);
    }
}

#[test]
fn aligns_the_reset_icon_with_the_footer_text() {
    let mut canvas = Canvas::new();
    let credits = ResetCredits {
        available_count: 2,
        earliest_expires_at: None,
    };
    draw_reset_credits(&mut canvas, Some(&credits), None);
    let ink = Color::Blue;
    let (_, icon_top, _, icon_bottom) = occupied_bounds(&canvas, ink, 0..32, 100..SIZE);
    let (_, count_top, _, count_bottom) = occupied_bounds(&canvas, ink, 32..SIZE, 100..SIZE);
    assert_eq!((icon_top, icon_bottom), (count_top, count_bottom));
}

#[test]
fn reuses_only_unchanged_images() {
    let mut image = TileImage::default();
    let view = &tile_states(0)[2];
    let initial = image.render_at(view, 1).unwrap().to_owned();
    assert!(initial.starts_with("data:image/png;base64,iVBOR"));
    // Changing the wall clock alone doesn't change the displayed minute.
    assert!(Timing::at(view, 1) == Timing::at(view, 5));
    assert_eq!(image.render_at(view, 5).unwrap(), initial);
    assert_ne!(image.render_at(view, 61).unwrap(), initial);
    assert_ne!(
        image.render_at(&TileView::Unconfigured, 61).unwrap(),
        initial
    );
    assert_eq!(image.render_at(view, 1).unwrap(), initial);
}

#[test]
fn refreshes_the_marker_and_expiry_color_without_a_countdown_change() {
    let limits = |windows, reset_credits| TileView::Limits {
        label: "TEAM".into(),
        snapshot: Arc::new(UsageSnapshot {
            windows,
            reset_credits,
        }),
        codex_credits: true,
        freshness: Freshness::Ready,
    };
    let short = LimitWindow {
        resets_at: Some(60),
        ..window(50, 1)
    };
    let marker = limits(vec![short], None);
    let mut image = TileImage::default();
    let full = image.render_at(&marker, 0).unwrap().to_owned();
    assert_ne!(image.render_at(&marker, 1).unwrap(), full);
    assert_eq!(image.render_at(&marker, 0).unwrap(), full);

    for boundary in [86_400, 604_800] {
        let expiry = limits(vec![], resets(1, Some(boundary + 1)));
        let before = image.render_at(&expiry, 0).unwrap().to_owned();
        assert_ne!(image.render_at(&expiry, 1).unwrap(), before);
        assert_eq!(image.render_at(&expiry, 0).unwrap(), before);
    }
}

#[test]
fn refreshes_for_new_data_labels_and_freshness_at_the_same_time() {
    let mut image = TileImage::default();
    let mut last = String::new();
    for (label, remaining, freshness) in [
        ("A", 50, Freshness::Ready),
        ("B", 50, Freshness::Ready),
        ("B", 49, Freshness::Ready),
        ("B", 49, Freshness::Refreshing),
        ("B", 49, Freshness::Stale),
    ] {
        let view = TileView::Limits {
            label: label.into(),
            snapshot: Arc::new(UsageSnapshot {
                windows: vec![window(remaining, 300)],
                reset_credits: None,
            }),
            codex_credits: false,
            freshness,
        };
        let current = image.render_at(&view, 0).unwrap();
        assert_ne!(current, last);
        last = current.to_owned();
    }
}
