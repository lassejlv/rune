//! Terminal grid rows of printable ASCII in a fixed-pitch face, laid out from a shaper-verified
//! template instead of shaped.
//!
//! A terminal's screen is mostly such rows, and shaping a fresh row through Parley (building
//! and resolving its styles, querying fonts per run, then the shaper) is most of what painting a
//! screen of new output costs. In a fixed-pitch face without pair kerning or ligatures, glyph `i`
//! of a row is the glyph of its character at `i` advances, so a row can be laid out by table.
//!
//! A template is made per style variant (the row's style with a span's weight and italic) and
//! scale the first time a row needs it, from Parley's own output for that variant, and used only
//! when proven to give the same glyphs and pens as shaping:
//! 1. The 95 printable ASCII characters, shaped as a grid row is shaped, come out as one run in
//!    one face, one glyph per character, all with the same advance.
//! 2. An order-2 De Bruijn sequence over them (every ordered pair once) shapes to each
//!    character's template glyph and offsets at `i` advances: no pair kerning, pair ligature or
//!    pair contextual rule applies.
//! 3. No other active lookup in the face's tables can act on a run of printable ASCII
//!    ([`tables`]): no ligature, contextual rule or attachment that could reach past a pair.
//!
//! A row whose text and spans fit verified templates of one advance and baseline is laid out
//! from them ([`AsciiRow`]); any other row is shaped as before.

use std::rc::Rc;

use parley::{Alignment, PositionedLayoutItem};
use rune_core::HashMap;
use skrifa::raw::FontRef;

use crate::atlas::glyph_emit::{Face, line_glyph_bytes};
use crate::{Ink, Span, TextDir, TextInput, TextSystem};

mod tables;

/// Printable ASCII, `0x20..=0x7e`.
const FIRST: u8 = 0x20;
const COUNT: usize = 95;
/// Style variants kept at most (each a few hundred bytes).
const MAX_FACES: usize = 64;

/// One style variant's template: each printable character's glyph and offsets in one face.
pub(crate) struct AsciiFace {
    pub(crate) face: Face,
    pub(crate) coords: Vec<i16>,
    pub(crate) ids: [u32; COUNT],
    pub(crate) offsets: [[f32; 2]; COUNT],
    pub(crate) advance: f32,
}

/// A grid row laid out from [`AsciiFace`] templates: its visible glyphs and full width.
#[doc(hidden)]
pub struct AsciiRow {
    pub(crate) faces: Vec<Rc<AsciiFace>>,
    pub(crate) glyphs: Vec<AsciiGlyph>,
    width: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct AsciiGlyph {
    /// Pen before the glyph (device px from the line's start).
    pub(crate) pen: f32,
    pub(crate) byte: u32,
    /// Index into [`AsciiRow::faces`].
    pub(crate) face: u8,
    /// The character, less [`FIRST`].
    pub(crate) ch: u8,
}

impl AsciiRow {
    /// The width the row's characters advance (device px), as `Layout::full_width` gives it.
    pub fn full_width(&self) -> f32 {
        self.width
    }

    /// The baseline from the line's top (device px).
    pub fn baseline(&self) -> f32 {
        self.faces[0].face.baseline
    }
}

/// Templates by style variant and scale; `None` marks a variant shaping must handle.
#[derive(Default)]
pub(crate) struct GridAsciiCache {
    faces: HashMap<u64, Option<Rc<AsciiFace>>>,
}

impl GridAsciiCache {
    pub(crate) fn clear(&mut self) {
        self.faces = Default::default();
    }
}

impl TextSystem {
    /// `spec`'s line laid out as [`Self::layout_grid_spec`] would shape it, from verified
    /// templates, when it is one line of printable ASCII whose spans only colour it or set its
    /// weight and italic; `None` when it has to be shaped.
    #[doc(hidden)]
    pub fn layout_grid_ascii(&mut self, spec: &TextInput<'_>, scale: f32, align: Alignment) -> Option<AsciiRow> {
        let text = spec.content.as_bytes();
        if !eligible_input(spec) || !text.iter().all(|b| (FIRST..FIRST + COUNT as u8).contains(b)) {
            return None;
        }
        let mut faces = vec![self.ascii_face(spec, scale, align, None)?];
        let mut variants: Vec<(Option<u32>, bool)> = vec![(None, false)];
        // Each span's variant index into `faces`, and the spans in byte order.
        let mut span_faces = Vec::with_capacity(spec.spans.len());
        let mut end = 0;
        for s in spec.spans {
            if !paint_or_face_only(s) || (s.start as usize) < end || s.end < s.start {
                return None;
            }
            end = s.end as usize;
            let variant = (s.weight.map(f32::to_bits), s.italic);
            let at = match variants.iter().position(|&v| v == variant) {
                Some(at) => at,
                None => {
                    let face = self.ascii_face(spec, scale, align, Some(s))?;
                    if face.advance.to_bits() != faces[0].advance.to_bits() || face.face.baseline.to_bits() != faces[0].face.baseline.to_bits() {
                        return None;
                    }
                    faces.push(face);
                    variants.push(variant);
                    variants.len() - 1
                }
            };
            span_faces.push(u8::try_from(at).ok()?);
        }
        let advance = faces[0].advance;
        let mut glyphs = Vec::with_capacity(text.len());
        let (mut pen, mut si) = (0.0f32, 0usize);
        for (i, &b) in text.iter().enumerate() {
            while spec.spans.get(si).is_some_and(|s| s.end as usize <= i) {
                si += 1;
            }
            let face = match spec.spans.get(si) {
                Some(s) if s.start as usize <= i => span_faces[si],
                _ => 0,
            };
            if b != b' ' {
                glyphs.push(AsciiGlyph { pen, byte: i as u32, face, ch: b - FIRST });
            }
            pen += advance;
        }
        Some(AsciiRow { faces, glyphs, width: pen })
    }

    /// The template of `spec`'s style with `span`'s weight and italic, made and verified the
    /// first time it is asked for.
    fn ascii_face(&mut self, spec: &TextInput<'_>, scale: f32, align: Alignment, span: Option<&Span>) -> Option<Rc<AsciiFace>> {
        let key = variant_key(spec, scale, align, span);
        if let Some(found) = self.grid_ascii.faces.get(&key) {
            return found.clone();
        }
        let made = self.verify_ascii_face(spec, scale, align, span).map(Rc::new);
        if self.grid_ascii.faces.len() >= MAX_FACES {
            self.grid_ascii.faces.clear();
        }
        self.grid_ascii.faces.insert(key, made.clone());
        made
    }

    fn verify_ascii_face(&mut self, spec: &TextInput<'_>, scale: f32, align: Alignment, span: Option<&Span>) -> Option<AsciiFace> {
        let probe: Vec<u8> = (0..COUNT as u8).map(|i| FIRST + i).collect();
        let (layout, glyphs) = self.shape_grid_probe(spec, scale, align, span, &probe)?;
        let mut coords = Vec::new();
        let face = {
            let line = layout.get(0)?;
            let PositionedLayoutItem::GlyphRun(run) = line.items().next()? else { return None };
            Face::of(&run, &mut coords)
        };
        let mut ids = [0u32; COUNT];
        let mut offsets = [[0.0f32; 2]; COUNT];
        for (i, g) in glyphs.iter().enumerate() {
            ids[i] = g.id;
            offsets[i] = [g.x, g.y];
        }
        let font = FontRef::from_index(face.font.data.as_ref(), face.font.index).ok()?;
        if face.bold || face.skew != 0 || !tables::plain_tables(&font, spec.style, &ids) {
            return None;
        }
        let advance = glyphs[0].advance;
        // Every ordered pair once: the same glyph and offsets at `i` advances, or the face
        // kerns, ligates or substitutes in context.
        let pairs: Vec<u8> = de_bruijn_pairs(COUNT as u8).into_iter().map(|c| FIRST + c).collect();
        let (_, shaped) = self.shape_grid_probe(spec, scale, align, span, &pairs)?;
        let mut pen = 0.0f32;
        for (g, &b) in shaped.iter().zip(&pairs) {
            let c = usize::from(b - FIRST);
            if g.id != ids[c] || g.x.to_bits() != offsets[c][0].to_bits() || g.y.to_bits() != offsets[c][1].to_bits() || g.rel.to_bits() != pen.to_bits() {
                return None;
            }
            pen += advance;
        }
        Some(AsciiFace { face, coords, ids, offsets, advance })
    }

    /// `text` shaped as a grid row of `spec`'s style (with `span`'s weight and italic over all
    /// of it), when it comes out as one left-to-right line of one run in one face, one glyph
    /// per byte in order, all of one advance.
    fn shape_grid_probe(&mut self, spec: &TextInput<'_>, scale: f32, align: Alignment, span: Option<&Span>, text: &[u8]) -> Option<(Rc<parley::Layout<Ink>>, Vec<ProbeGlyph>)> {
        let content = std::str::from_utf8(text).ok()?;
        let spans: Vec<Span> = span
            .map(|s| Span { start: 0, end: text.len() as u32, weight: s.weight, italic: s.italic, ..Span::default() })
            .into_iter()
            .collect();
        let input = TextInput { content, spans: &spans, ..*spec };
        let layout = self.layout_grid_spec(&input, scale, None, align);
        if layout.len() != 1 || layout.is_rtl() || layout.inline_boxes().next().is_some() {
            return None;
        }
        let line = layout.get(0)?;
        let mut items = line.items();
        let PositionedLayoutItem::GlyphRun(run) = items.next()? else { return None };
        if items.next().is_some() || run.run().is_rtl() || crate::is_hidden_size(run.run().font_size()) {
            return None;
        }
        let mut bytes = Vec::with_capacity(text.len());
        line_glyph_bytes(&line, &mut bytes);
        if bytes.len() != text.len() || bytes.iter().enumerate().any(|(i, &b)| b as usize != i) {
            return None;
        }
        let mut glyphs = Vec::with_capacity(text.len());
        let mut rel = run.offset();
        let mut advance = None;
        for g in run.glyphs() {
            if *advance.get_or_insert(g.advance) != g.advance {
                return None;
            }
            glyphs.push(ProbeGlyph { id: g.id, rel, x: g.x, y: g.y, advance: g.advance });
            rel += g.advance;
        }
        let whole = glyphs.len() == text.len() && run.offset() == 0.0;
        drop(items);
        whole.then_some((layout.clone(), glyphs))
    }
}

struct ProbeGlyph {
    id: u32,
    rel: f32,
    x: f32,
    y: f32,
    advance: f32,
}

/// Whether a grid row's input can be laid out by table: one unwrapped left-to-right line with
/// nothing inline but its text.
fn eligible_input(spec: &TextInput<'_>) -> bool {
    matches!(spec.dir, TextDir::ByteOrder | TextDir::Fixed(crate::Flow::Ltr))
        && spec.blocks.iter().all(|&b| b == crate::Block::Paragraph)
        && spec.pills.is_empty()
        && spec.span_boxes.is_empty()
        && spec.inline_boxes.is_empty()
        && spec.line_widgets.is_empty()
        && spec.span_styles.is_empty()
        && spec.element_features.is_empty()
        && spec.line_layouts.is_empty()
        && spec.text_indent == 0.0
        && spec.hanging_indent == crate::HangingIndent::None
        && !spec.wrap_anywhere
        && !spec.pretty
        && !spec.total_fit
        && !spec.redacted
        && !spec.by_line
        && !spec.by_paragraph
        && spec.style.tracking == 0.0
}

/// A span that only colours its text or picks its weight and italic.
fn paint_or_face_only(s: &Span) -> bool {
    !s.mono && s.size.is_none() && s.bg.is_none() && s.underline.is_none()
}

fn variant_key(spec: &TextInput<'_>, scale: f32, align: Alignment, span: Option<&Span>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rune_motion::Fx::default();
    spec.style.hash(&mut h);
    scale.to_bits().hash(&mut h);
    std::mem::discriminant(&align).hash(&mut h);
    (spec.is_byte_order(), spec.line_height_mode, spec.mono_tab_columns, spec.blocks.len()).hash(&mut h);
    span.map(|s| (s.weight.map(f32::to_bits), s.italic)).hash(&mut h);
    h.finish()
}

/// An order-2 De Bruijn sequence over `0..k`, as a string to shape: every ordered pair occurs
/// once (the Lyndon words of length 1 and 2 in order, then the first symbol to close the cycle).
fn de_bruijn_pairs(k: u8) -> Vec<u8> {
    let mut seq = Vec::with_capacity(usize::from(k) * usize::from(k) + 1);
    for i in 0..k {
        seq.push(i);
        for j in i + 1..k {
            seq.push(i);
            seq.push(j);
        }
    }
    seq.push(0);
    seq
}

#[cfg(test)]
mod tests;
