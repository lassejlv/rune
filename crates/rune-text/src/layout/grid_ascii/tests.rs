use rune_core::color::Color;
use rune_core::tok::TextStyle;

use super::*;
use crate::{GlyphQuad, TextSystem};

const INTER_REGULAR: &[u8] = include_bytes!("../../../../rune/assets/Inter-Regular.ttf");
const IBM_PLEX_MONO: &[u8] = include_bytes!("../../../../rune/assets/IBMPlexMono-Regular.ttf");

fn text() -> TextSystem {
    TextSystem::new(&[INTER_REGULAR, IBM_PLEX_MONO], ("Inter", "IBM Plex Mono"))
}

fn mono() -> TextStyle {
    TextStyle::new(14.0, 400.0).lh(18.0).mono()
}

fn row<'a>(content: &'a str, spans: &'a [Span], style: TextStyle) -> TextInput<'a> {
    TextInput { dir: TextDir::ByteOrder, ..TextInput::plain(content, spans, style) }
}

fn quad_bits(qs: &[GlyphQuad]) -> Vec<([u32; 4], [u32; 2], u32)> {
    qs.iter().map(|q| (q.rect.map(f32::to_bits), q.uv.map(f32::to_bits), q.ink)).collect()
}

#[test]
fn de_bruijn_pairs_hold_every_ordered_pair_once() {
    let seq = de_bruijn_pairs(5);
    assert_eq!(seq.len(), 26);
    let mut seen = std::collections::HashSet::new();
    for w in seq.windows(2) {
        assert!(seen.insert((w[0], w[1])), "pair {w:?} twice");
    }
    assert_eq!(seen.len(), 25);
}

#[test]
fn a_fixed_pitch_row_draws_the_quads_shaping_draws() {
    let mut ts = text();
    let red = Color { r: 0.9, g: 0.2, b: 0.2, a: 1.0 };
    let line = "fn main() { let x = 42; }  // ok ~ $HOME";
    let spans = [Span::new(0, 2).color(red), Span::new(12, 15).color(red), Span::new(26, 28).color(red)];
    for scale in [1.0, 1.5, 2.0] {
        let input = row(line, &spans, mono());
        let fast = ts.layout_grid_ascii(&input, scale, Alignment::Start).expect("IBM Plex Mono lays out by table");
        let shaped = ts.layout_grid_spec(&input, scale, None, Alignment::Start);
        assert_eq!(fast.full_width().to_bits(), shaped.full_width().to_bits());
        assert_eq!(fast.baseline().to_bits(), shaped.get(0).unwrap().metrics().baseline.to_bits());
        let origin = [12.5 * scale, 30.0 * scale];
        ts.set_glyph_inks(Color::WHITE, &spans);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        ts.glyphs_for_grid_ascii(&fast, origin, &mut a);
        ts.glyphs_in_band(&shaped, origin, 1.0, false, f32::MIN..f32::MAX, &mut b);
        assert!(!a.is_empty());
        assert_eq!(quad_bits(&a), quad_bits(&b), "scale {scale}");
    }
}

/// A terminal snaps its cells to whole device pixels and tracks the row's line by the
/// difference: the table lays such a row out at the tracked pitch, as shaping does.
#[test]
fn a_tracked_row_draws_the_quads_shaping_draws() {
    let mut ts = text();
    let line = "drwxr-xr-x  5 lasse staff  160 Dec 10 20:17 crates";
    for (scale, tracking) in [(1.0, 0.4), (2.0, 0.07), (2.0, -0.12)] {
        let style = TextStyle { tracking, ..mono() };
        let input = row(line, &[], style);
        let fast = ts.layout_grid_ascii(&input, scale, Alignment::Start).expect("tracking keeps the table");
        let shaped = ts.layout_grid_spec(&input, scale, None, Alignment::Start);
        assert_eq!(fast.full_width().to_bits(), shaped.full_width().to_bits(), "tracking {tracking}");
        let untracked = ts.layout_grid_ascii(&row(line, &[], mono()), scale, Alignment::Start).unwrap();
        let per = (fast.full_width() - untracked.full_width()) / scale / line.len() as f32;
        assert!((per - tracking).abs() < 1e-3, "{per} a cell for tracking {tracking}");
        let origin = [12.0 * scale, 30.0 * scale];
        ts.set_glyph_inks(Color::WHITE, &[]);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        ts.glyphs_for_grid_ascii(&fast, origin, &mut a);
        ts.glyphs_in_band(&shaped, origin, 1.0, false, f32::MIN..f32::MAX, &mut b);
        assert_eq!(quad_bits(&a), quad_bits(&b), "scale {scale}, tracking {tracking}");
    }
}

#[test]
fn rows_a_table_cannot_lay_out_are_shaped() {
    let mut ts = text();
    let sans = TextStyle::new(14.0, 400.0).lh(18.0);
    assert!(ts.layout_grid_ascii(&row("proportional", &[], sans), 1.0, Alignment::Start).is_none(), "Inter is not fixed-pitch");
    assert!(ts.layout_grid_ascii(&row("café", &[], mono()), 1.0, Alignment::Start).is_none(), "not ASCII");
    assert!(ts.layout_grid_ascii(&row("tab\there", &[], mono()), 1.0, Alignment::Start).is_none(), "a control character");
    let underline = [Span::new(0, 4).underline(Color::WHITE)];
    assert!(ts.layout_grid_ascii(&row("link here", &underline, mono()), 1.0, Alignment::Start).is_none(), "a decorated span");
    let rtl = TextInput { dir: TextDir::Fixed(crate::Flow::Rtl), ..row("abc", &[], mono()) };
    assert!(ts.layout_grid_ascii(&rtl, 1.0, Alignment::Start).is_none(), "right to left");
    let overlapping = [Span::new(0, 4).weight(700.0), Span::new(2, 6).italic()];
    assert!(ts.layout_grid_ascii(&row("abcdefgh", &overlapping, mono()), 1.0, Alignment::Start).is_none(), "overlapping spans");
}

#[test]
fn a_template_is_verified_once_per_variant() {
    let mut ts = text();
    let input = row("one", &[], mono());
    assert!(ts.layout_grid_ascii(&input, 1.0, Alignment::Start).is_some());
    let made = ts.grid_ascii.faces.len();
    for line in ["two", "three", "a much longer line of output"] {
        assert!(ts.layout_grid_ascii(&row(line, &[], mono()), 1.0, Alignment::Start).is_some());
    }
    assert_eq!(ts.grid_ascii.faces.len(), made, "rows of one style share its template");
    assert!(ts.layout_grid_ascii(&input, 2.0, Alignment::Start).is_some());
    assert_eq!(ts.grid_ascii.faces.len(), made + 1, "another scale is another template");
}

#[test]
fn a_ligature_of_printable_characters_keeps_rows_shaped_and_one_of_other_glyphs_does_not() {
    use crate::layout::tabular::tests::{build_single_ligature_gsub, gid_of, patch_sfnt_table};
    let g = |c| gid_of(IBM_PLEX_MONO, c);
    let style = TextStyle::new(14.0, 400.0).lh(18.0);
    let pairs: Vec<u8> = de_bruijn_pairs(COUNT as u8).into_iter().map(|c| FIRST + c).collect();
    assert!(!pairs.windows(3).any(|w| w == b"abc"), "only the table check can see an `abc` ligature");
    let abc = patch_sfnt_table(IBM_PLEX_MONO, *b"GSUB", &build_single_ligature_gsub(&[g('a'), g('b'), g('c')], g('X')));
    let mut ts = TextSystem::new_local(&[abc], ("IBM Plex Mono", "IBM Plex Mono"));
    assert!(ts.layout_grid_ascii(&row("xyz", &[], style), 1.0, Alignment::Start).is_none());
    let input = row("abc", &[], style);
    let shaped = ts.layout_grid_spec(&input, 1.0, None, Alignment::Start);
    ts.set_glyph_inks(Color::WHITE, &[]);
    let mut quads = Vec::new();
    ts.glyphs_in_band(&shaped, [0.0; 2], 1.0, false, f32::MIN..f32::MAX, &mut quads);
    assert_eq!(quads.len(), 1, "shaping ligates `abc`");

    // As fonts ligate other scripts: glyphs no printable character reaches.
    let accents = patch_sfnt_table(IBM_PLEX_MONO, *b"GSUB", &build_single_ligature_gsub(&[g('é'), g('è'), g('ê')], g('X')));
    let mut ts = TextSystem::new_local(&[accents], ("IBM Plex Mono", "IBM Plex Mono"));
    let fast = ts.layout_grid_ascii(&input, 2.0, Alignment::Start).expect("lays out by table");
    let shaped = ts.layout_grid_spec(&input, 2.0, None, Alignment::Start);
    ts.set_glyph_inks(Color::WHITE, &[]);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    ts.glyphs_for_grid_ascii(&fast, [0.0; 2], &mut a);
    ts.glyphs_in_band(&shaped, [0.0; 2], 1.0, false, f32::MIN..f32::MAX, &mut b);
    assert_eq!(quad_bits(&a), quad_bits(&b));
}
