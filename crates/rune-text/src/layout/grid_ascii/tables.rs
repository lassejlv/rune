//! Fail-closed check that nothing in a face's OpenType tables acts on a row of printable ASCII
//! beyond what a template's probes shaped. The probes shape every character alone and every
//! ordered pair, which settles context-free substitution and single or pair positioning. A face
//! passes only when no other active lookup (ligature, multiple, alternate, reverse and contextual
//! substitution, cursive and mark attachment, contextual positioning) can match a run of the
//! glyphs printable ASCII reaches, and it has no AAT state tables or `kern` state machines.

use rune_core::tok::TextStyle;
use skrifa::raw::tables::gpos::PositionSubtables;
use skrifa::raw::tables::gsub::{LigatureSubstFormat1, SingleSubst, SubstitutionSubtables};
use skrifa::raw::tables::layout::{ChainedSequenceContext, ClassDef, CoverageTable, LookupFlag, SequenceContext};
use skrifa::raw::types::BigEndian;
use skrifa::raw::{FontRef, ReadError, TableProvider};
use skrifa::{GlyphId16, MetadataProvider, Tag};

use super::{COUNT, FIRST};
use crate::layout::tabular::tables::{active_feature_tags, collect_active_lookups};

/// Whether a template of `font` in `style`, whose shaped glyphs are `shaped`, holds in every
/// row (see the module docs).
pub(super) fn plain_tables(font: &FontRef<'_>, style: TextStyle, shaped: &[u32]) -> bool {
    if [b"morx", b"mort", b"kerx"].iter().any(|t| font.table_data(Tag::new(t)).is_some()) {
        return false;
    }
    if font.table_data(Tag::new(b"kern")).is_some() {
        let Ok(kern) = font.kern() else { return false };
        if kern.subtables().any(|s| s.map_or(true, |s| s.is_state_machine() || s.is_cross_stream())) {
            return false;
        }
    }
    let charmap = font.charmap();
    let mut reach = Vec::with_capacity(COUNT);
    for b in FIRST..FIRST + COUNT as u8 {
        let Some(g) = charmap.map(char::from(b)).and_then(|g| u16::try_from(g.to_u32()).ok()) else { return false };
        push_unique(&mut reach, GlyphId16::new(g));
    }
    let tags = active_feature_tags(style);
    if font.table_data(Tag::new(b"GSUB")).is_some() && !plain_gsub(font, &tags, &mut reach) {
        return false;
    }
    shaped.iter().all(|&g| u16::try_from(g).is_ok_and(|g| reach.contains(&GlyphId16::new(g))))
        && bases_only(font, &reach)
        && (font.table_data(Tag::new(b"GPOS")).is_none() || plain_gpos(font, &tags, &reach))
}

/// Grows `reach` by the active single substitutions (to a fixed point, so stage order doesn't
/// matter) and checks that no other active substitution can match it.
fn plain_gsub(font: &FontRef<'_>, tags: &[Tag], reach: &mut Vec<GlyphId16>) -> bool {
    let Ok(gsub) = font.gsub() else { return false };
    let (Ok(features), Ok(list)) = (gsub.feature_list(), gsub.lookup_list()) else { return false };
    let Some(active) = collect_active_lookups(&features, gsub.feature_variations(), tags) else { return false };
    let lookups = list.lookups();
    let Ok(subtables) = active.iter().map(|&i| lookups.get(usize::from(i))?.subtables()).collect::<Result<Vec<_>, _>>() else {
        return false;
    };
    loop {
        let before = reach.len();
        for subs in &subtables {
            let SubstitutionSubtables::Single(subs) = subs else { continue };
            for sub in subs.iter() {
                let Ok(sub) = sub else { return false };
                for i in 0..reach.len() {
                    match single(&sub, reach[i]) {
                        Ok(Some(g)) => push_unique(reach, g),
                        Ok(None) => {}
                        Err(_) => return false,
                    }
                }
            }
        }
        if reach.len() == before {
            break;
        }
    }
    let reach = &reach[..];
    subtables.iter().all(|subs| match subs {
        SubstitutionSubtables::EmptyExtension | SubstitutionSubtables::Single(_) => true,
        SubstitutionSubtables::Multiple(subs) => misses(subs.iter(), reach, |s| s.coverage()),
        SubstitutionSubtables::Alternate(subs) => misses(subs.iter(), reach, |s| s.coverage()),
        SubstitutionSubtables::Ligature(subs) => subs.iter().all(|s| s.is_ok_and(|s| !ligates(&s, reach))),
        SubstitutionSubtables::Contextual(subs) => subs.iter().all(|s| s.is_ok_and(|s| !context_matches(&s, reach))),
        SubstitutionSubtables::ChainContextual(subs) => subs.iter().all(|s| s.is_ok_and(|s| !chain_matches(&s, reach))),
        SubstitutionSubtables::Reverse(subs) => subs.iter().all(|s| {
            s.is_ok_and(|s| {
                let covs = std::iter::once(s.coverage()).chain(s.backtrack_coverages().iter()).chain(s.lookahead_coverages().iter());
                !all_hit(covs, reach)
            })
        }),
    })
}

/// Whether every active positioning lookup that can act on `reach` is single or pair
/// positioning over adjacent glyphs, which the probes shaped.
fn plain_gpos(font: &FontRef<'_>, tags: &[Tag], reach: &[GlyphId16]) -> bool {
    let Ok(gpos) = font.gpos() else { return false };
    let (Ok(features), Ok(list)) = (gpos.feature_list(), gpos.lookup_list()) else { return false };
    let Some(active) = collect_active_lookups(&features, gpos.feature_variations(), tags) else { return false };
    let lookups = list.lookups();
    active.iter().all(|&i| {
        let Ok(lookup) = lookups.get(usize::from(i)) else { return false };
        let Ok(subs) = lookup.subtables() else { return false };
        match subs {
            PositionSubtables::EmptyExtension | PositionSubtables::Single(_) => true,
            PositionSubtables::Pair(_) => !lookup.lookup_flag().contains(LookupFlag::IGNORE_BASE_GLYPHS),
            PositionSubtables::Cursive(subs) => misses(subs.iter(), reach, |s| s.coverage()),
            PositionSubtables::MarkToBase(subs) => misses(subs.iter(), reach, |s| s.mark_coverage()),
            PositionSubtables::MarkToLig(subs) => misses(subs.iter(), reach, |s| s.mark_coverage()),
            PositionSubtables::MarkToMark(subs) => misses(subs.iter(), reach, |s| s.mark1_coverage()),
            PositionSubtables::Contextual(subs) => subs.iter().all(|s| s.is_ok_and(|s| !context_matches(&s, reach))),
            PositionSubtables::ChainContextual(subs) => subs.iter().all(|s| s.is_ok_and(|s| !chain_matches(&s, reach))),
        }
    })
}

/// Whether `GDEF` classes none of `reach` as a ligature or mark, so lookup flags that skip
/// those can't bring glyphs together that the pair probe never put side by side.
fn bases_only(font: &FontRef<'_>, reach: &[GlyphId16]) -> bool {
    match font.gdef() {
        Ok(gdef) => match gdef.glyph_class_def() {
            Some(Ok(classes)) => reach.iter().all(|&g| !matches!(classes.get(g), 2 | 3)),
            Some(Err(_)) => false,
            None => true,
        },
        Err(_) => font.table_data(Tag::new(b"GDEF")).is_none(),
    }
}

fn single(sub: &SingleSubst<'_>, g: GlyphId16) -> Result<Option<GlyphId16>, ReadError> {
    Ok(match sub {
        SingleSubst::Format1(f) => f.coverage()?.get(g).map(|_| GlyphId16::new(g.to_u16().wrapping_add_signed(f.delta_glyph_id()))),
        SingleSubst::Format2(f) => match f.coverage()?.get(g) {
            Some(i) => Some(f.substitute_glyph_ids().get(usize::from(i)).ok_or(ReadError::OutOfBounds)?.get()),
            None => None,
        },
    })
}

/// Whether no subtable's coverage holds a glyph of `reach` (false when one can't be read).
fn misses<'a, T>(
    subs: impl Iterator<Item = Result<T, ReadError>>,
    reach: &[GlyphId16],
    coverage: impl Fn(&T) -> Result<CoverageTable<'a>, ReadError>,
) -> bool {
    subs.map(|s| s.and_then(|s| coverage(&s))).all(|c| c.is_ok_and(|c| !hits(&c, reach)))
}

/// Whether one of `sub`'s ligatures is made only of glyphs in `reach` (or can't be read).
fn ligates(sub: &LigatureSubstFormat1<'_>, reach: &[GlyphId16]) -> bool {
    let Ok(coverage) = sub.coverage() else { return true };
    let sets = sub.ligature_sets();
    reach.iter().filter_map(|&g| coverage.get(g)).any(|i| match sets.get(usize::from(i)) {
        Ok(set) => set.ligatures().iter().any(|l| l.map_or(true, |l| within(l.component_glyph_ids(), reach))),
        Err(_) => true,
    })
}

/// Whether a rule of `ctx` can match a run of glyphs in `reach` (or can't be read).
fn context_matches(ctx: &SequenceContext<'_>, reach: &[GlyphId16]) -> bool {
    match ctx {
        SequenceContext::Format1(f) => {
            let Ok(coverage) = f.coverage() else { return true };
            let sets = f.seq_rule_sets();
            reach.iter().filter_map(|&g| coverage.get(g)).any(|i| match sets.get(usize::from(i)) {
                None => false,
                Some(Err(_)) => true,
                Some(Ok(set)) => set.seq_rules().iter().any(|r| r.map_or(true, |r| within(r.input_sequence(), reach))),
            })
        }
        SequenceContext::Format2(f) => {
            let (Ok(coverage), Ok(classes)) = (f.coverage(), f.class_def()) else { return true };
            let held = classes_of(&classes, reach);
            let sets = f.class_seq_rule_sets();
            firsts(&coverage, &classes, reach).any(|c| match sets.get(usize::from(c)) {
                None => false,
                Some(Err(_)) => true,
                Some(Ok(set)) => set.class_seq_rules().iter().any(|r| r.map_or(true, |r| in_classes(r.input_sequence(), &held))),
            })
        }
        SequenceContext::Format3(f) => all_hit(f.coverages().iter(), reach),
    }
}

/// [`context_matches`] for chained rules, whose backtrack and lookahead must match too.
fn chain_matches(ctx: &ChainedSequenceContext<'_>, reach: &[GlyphId16]) -> bool {
    match ctx {
        ChainedSequenceContext::Format1(f) => {
            let Ok(coverage) = f.coverage() else { return true };
            let sets = f.chained_seq_rule_sets();
            reach.iter().filter_map(|&g| coverage.get(g)).any(|i| match sets.get(usize::from(i)) {
                None => false,
                Some(Err(_)) => true,
                Some(Ok(set)) => set.chained_seq_rules().iter().any(|r| {
                    r.map_or(true, |r| {
                        within(r.backtrack_sequence(), reach) && within(r.input_sequence(), reach) && within(r.lookahead_sequence(), reach)
                    })
                }),
            })
        }
        ChainedSequenceContext::Format2(f) => {
            let (Ok(coverage), Ok(back), Ok(input), Ok(ahead)) =
                (f.coverage(), f.backtrack_class_def(), f.input_class_def(), f.lookahead_class_def())
            else {
                return true;
            };
            let held = [classes_of(&back, reach), classes_of(&input, reach), classes_of(&ahead, reach)];
            let sets = f.chained_class_seq_rule_sets();
            firsts(&coverage, &input, reach).any(|c| match sets.get(usize::from(c)) {
                None => false,
                Some(Err(_)) => true,
                Some(Ok(set)) => set.chained_class_seq_rules().iter().any(|r| {
                    r.map_or(true, |r| {
                        in_classes(r.backtrack_sequence(), &held[0])
                            && in_classes(r.input_sequence(), &held[1])
                            && in_classes(r.lookahead_sequence(), &held[2])
                    })
                }),
            })
        }
        ChainedSequenceContext::Format3(f) => {
            all_hit(f.backtrack_coverages().iter().chain(f.input_coverages().iter()).chain(f.lookahead_coverages().iter()), reach)
        }
    }
}

fn hits(coverage: &CoverageTable<'_>, reach: &[GlyphId16]) -> bool {
    reach.iter().any(|&g| coverage.get(g).is_some())
}

/// Whether every coverage holds a glyph of `reach` (or one can't be read).
fn all_hit<'a>(coverages: impl Iterator<Item = Result<CoverageTable<'a>, ReadError>>, reach: &[GlyphId16]) -> bool {
    coverages.into_iter().all(|c| c.map_or(true, |c| hits(&c, reach)))
}

fn within(glyphs: &[BigEndian<GlyphId16>], reach: &[GlyphId16]) -> bool {
    glyphs.iter().all(|g| reach.contains(&g.get()))
}

fn in_classes(classes: &[BigEndian<u16>], held: &[u16]) -> bool {
    classes.iter().all(|c| held.contains(&c.get()))
}

/// The classes `classes` gives the glyphs of `reach`.
fn classes_of(classes: &ClassDef<'_>, reach: &[GlyphId16]) -> Vec<u16> {
    let mut held: Vec<u16> = reach.iter().map(|&g| classes.get(g)).collect();
    held.sort_unstable();
    held.dedup();
    held
}

/// The classes of the glyphs of `reach` that `coverage` holds: the rule sets a rule can start in.
fn firsts<'a>(coverage: &'a CoverageTable<'_>, classes: &'a ClassDef<'_>, reach: &'a [GlyphId16]) -> impl Iterator<Item = u16> + 'a {
    reach.iter().filter(|&&g| coverage.get(g).is_some()).map(|&g| classes.get(g))
}

fn push_unique(v: &mut Vec<GlyphId16>, g: GlyphId16) {
    if !v.contains(&g) {
        v.push(g);
    }
}
