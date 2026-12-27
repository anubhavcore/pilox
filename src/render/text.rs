//! Text and icon glyphs as vector shapes (ARCHITECTURE §1, §4).
//!
//! DirectWrite lays the text out; a small `IDWriteTextRenderer` turns every glyph run into its
//! outline (`IDWriteFontFace::GetGlyphRunOutline`) inside one Direct2D path geometry, which
//! becomes a `CompositionPath`. The compositor fills it with a theme colour brush, so:
//! * no D3D device, no D2D device and no drawing surface exist in the process (a WARP device
//!   and its stack cost about 11 MB of working set and could not be released while surfaces
//!   exist),
//! * a theme switch only recolours brushes, and a DPI change only rescales the shapes.
//!
//! Text is re-shaped only when it changes, never in the tick.
//!
//! Quicksand (SIL OFL 1.1, assets/fonts/OFL.txt) is compiled in and always resolvable by name:
//! its bytes are part of the read-only image (shared, not private bytes) and DirectWrite reads
//! them in place through an in-memory font file loader. The built-in family "Pilox Stencil"
//! (modules/widgets/stencil.rs) is not a font: a line asking for it is built from polygons.

use windows::core::{implement, w, Interface, Result, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Graphics::Direct2D::Common::{
    ID2D1SimplifiedGeometrySink, ID2D1SimplifiedGeometrySink_Impl, D2D1_BEZIER_SEGMENT,
    D2D1_FIGURE_BEGIN, D2D1_FIGURE_END, D2D1_FILL_MODE, D2D1_FILL_MODE_WINDING, D2D1_PATH_SEGMENT,
};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory1, ID2D1PathGeometry1};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFactory6, IDWriteFontCollection,
    IDWriteFontSet, IDWriteInlineObject, IDWritePixelSnapping_Impl, IDWriteTextLayout,
    IDWriteTextLayout1, IDWriteTextLayout4, IDWriteTextRenderer, IDWriteTextRenderer_Impl,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_VALUE,
    DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_GLYPH_RUN, DWRITE_GLYPH_RUN_DESCRIPTION,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_MATRIX, DWRITE_MEASURING_MODE, DWRITE_STRIKETHROUGH,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_UNDERLINE,
};
use windows::UI::Composition::CompositionPath;
use windows_numerics::Vector2;

use super::shape::composition_path_from;
use crate::modules::widgets::{dotmatrix, stencil};

/// The variable Quicksand (Light..Bold, named instances included), embedded.
static QUICKSAND: &[u8] = include_bytes!("../../assets/fonts/Quicksand-Variable.ttf");
/// The built-in polygon face (Mond's weekday).
pub const STENCIL_FAMILY: &str = "Pilox Stencil";
/// The built-in LED dot-matrix face of the Matte Bento widgets (modules/widgets/dotmatrix.rs).
pub const DOT_FAMILY: &str = "Pilox Dot";
/// The interface's own face by name (`Face::Text`, the cards' titles and labels). An alias, not
/// a family: a clock whose owner picked "Bahnschrift" keeps that font's own line box.
pub const UI_FAMILY: &str = "Pilox Sans";
/// What `UI_FAMILY` stands for: it comes with Windows, so nothing is bundled.
const UI_FONT: PCWSTR = w!("Bahnschrift");
/// Stands in when somebody removed Bahnschrift.
const UI_FONT_ELSE: PCWSTR = w!("Segoe UI Variable Text");
/// The interface's line box and baseline, em. They are Segoe UI Variable's, which every view was
/// placed with; Bahnschrift's own box is 1.0 em high and would put text 0.12 em higher.
const UI_LINE: f32 = 1.33;
const UI_BASELINE: f32 = 1.079;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// The interface's face (`UI_FAMILY`).
    Text,
    /// Segoe Fluent Icons.
    Icons,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub face: Face,
    pub size: f32,
    pub semibold: bool,
    /// Tabular numerals (UI_SPEC §3).
    pub tabular: bool,
}

/// A free-form line (desktop widgets): any installed family, any weight, letter spacing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineStyle<'a> {
    /// Falls back to the default display family when it is not installed.
    pub family: &'a str,
    pub size: f32,
    /// 100..=900.
    pub weight: u16,
    /// Extra advance after every glyph, DIP (may be negative).
    pub spacing: f32,
}

/// A shaped line: glyph outlines in DIPs with the origin at the layout box's top-left.
pub struct Shaped {
    pub path: CompositionPath,
    /// Layout box in DIPs.
    pub size: (f32, f32),
    /// The outlines' ink box (left, top, right, bottom) in the same coordinates: what optical
    /// centring and tight stacking use (the layout box carries the line's leading).
    pub ink: [f32; 4],
}

pub struct TextShaper {
    dwrite: IDWriteFactory,
    fonts: IDWriteFontCollection,
    /// The bundled Quicksand plus the families from font files in the Pilox fonts folder;
    /// looked up before the system ones.
    own_fonts: IDWriteFontCollection,
    /// The bundled font alone, merged into every user set.
    bundled: IDWriteFontSet,
    d2d: ID2D1Factory1,
    icon_family: HSTRING,
    ui_family: HSTRING,
}

impl TextShaper {
    pub fn new(d2d: &ID2D1Factory1) -> Result<Self> {
        // SAFETY: plain factory creation.
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let mut fonts = None;
        // SAFETY: out-pointer is a live local.
        unsafe { dwrite.GetSystemFontCollection(&mut fonts, false)? };
        let fonts = fonts.ok_or(windows::core::Error::from(E_INVALIDARG))?;
        let icon_family = if has_family(&fonts, w!("Segoe Fluent Icons")) {
            HSTRING::from("Segoe Fluent Icons")
        } else {
            HSTRING::from("Segoe MDL2 Assets")
        };
        // SAFETY: both are static, null-terminated strings.
        let ui_family = unsafe {
            if has_family(&fonts, UI_FONT) {
                UI_FONT.to_hstring()
            } else {
                UI_FONT_ELSE.to_hstring()
            }
        };
        let bundled = bundled_set(&dwrite)?;
        let own_fonts = collection(&dwrite, &bundled, &[])?.0;
        Ok(Self {
            dwrite,
            fonts,
            own_fonts,
            bundled,
            d2d: d2d.clone(),
            icon_family,
            ui_family,
        })
    }

    /// Makes the families in `files` usable by name in `shape_spaced`, replacing any earlier
    /// set. Returns how many files DirectWrite accepted; an unreadable file is skipped.
    /// The bundled Quicksand stays in the set.
    pub fn set_user_fonts(&mut self, files: &[std::path::PathBuf]) -> Result<usize> {
        let (own, added) = collection(&self.dwrite, &self.bundled, files)?;
        self.own_fonts = own;
        Ok(added)
    }

    fn family(&self, face: Face) -> (HSTRING, &IDWriteFontCollection) {
        match face {
            Face::Text => (self.ui_family.clone(), &self.fonts),
            Face::Icons => (self.icon_family.clone(), &self.fonts),
        }
    }

    /// Width of one line in DIPs, without building its outlines (used to fit labels).
    pub fn measure(&self, text: &str, style: Style) -> Result<f32> {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: DirectWrite calls on live objects; `utf16` outlives the layout call.
        unsafe {
            let layout = self.layout(&utf16, style)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok(m.widthIncludingTrailingWhitespace.max(0.0))
        }
    }

    /// Lays out one line and returns its glyph outlines.
    pub fn shape(&self, text: &str, style: Style) -> Result<Shaped> {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: `utf16` outlives the layout; `outline` gets a layout of this factory.
        unsafe {
            let layout = self.layout(&utf16, style)?;
            self.outline(&layout)
        }
    }

    /// `shape`, with an ellipsis when the line is wider than `max` DIP: the longest beginning
    /// that fits. A few extra layouts for a line that does not fit; never from the tick.
    pub fn fit(&self, text: &str, style: Style, max: f32) -> Result<Shaped> {
        let whole = self.shape(text, style)?;
        if whole.size.0 <= max + 0.5 || max <= 0.0 {
            return Ok(whole);
        }
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let cut = |n: usize| {
            let end = ends.get(n).copied().unwrap_or(text.len());
            self.shape(&format!("{}\u{2026}", text[..end].trim_end()), style)
        };
        let (mut lo, mut hi) = (0usize, ends.len().saturating_sub(1));
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if cut(mid)?.size.0 <= max {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        cut(lo)
    }

    /// # Safety
    /// `utf16` must outlive the returned layout's use.
    unsafe fn layout(&self, utf16: &[u16], style: Style) -> Result<IDWriteTextLayout> {
        let weight = if style.semibold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let (family, fonts) = self.family(style.face);
        // SAFETY: DirectWrite calls on live objects; the caller keeps `utf16` alive.
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                &family,
                fonts,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.size,
                w!("en-us"),
            )?;
            let layout = self
                .dwrite
                .CreateTextLayout(utf16, &format, 4096.0, 4096.0)?;
            if style.face == Face::Text {
                ui_line_box(&layout, style.size)?;
            }
            if style.tabular {
                self.tabular(&layout, utf16.len())?;
            }
            Ok(layout)
        }
    }

    /// Digits of one width for the whole layout, so a ticking time holds still.
    ///
    /// # Safety
    /// `layout` must be a live layout of `len` UTF-16 units.
    unsafe fn tabular(&self, layout: &IDWriteTextLayout, len: usize) -> Result<()> {
        // SAFETY: DirectWrite calls on live objects.
        unsafe {
            let typo = self.dwrite.CreateTypography()?;
            typo.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            layout.SetTypography(
                &typo,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: len as u32,
                },
            )
        }
    }

    /// Lays out one line in any installed family with letter spacing.
    /// A built-in face first in the list ("Pilox Stencil": polygons, "Pilox Dot": LED dots)
    /// draws the line itself when it has every glyph; otherwise the next family is used.
    pub fn shape_spaced(&self, text: &str, style: LineStyle) -> Result<Shaped> {
        let built_in =
            |n: &str| n.eq_ignore_ascii_case(STENCIL_FAMILY) || n.eq_ignore_ascii_case(DOT_FAMILY);
        let first = families(style.family).find(|n| built_in(n) || self.available(n));
        if first.is_some_and(|n| n.eq_ignore_ascii_case(STENCIL_FAMILY)) {
            if let Some(st) = stencil::layout(text, style.size.max(1.0), style.spacing) {
                return Ok(Shaped {
                    path: self.figures(&st.figures)?,
                    size: (st.width, st.height),
                    ink: [0.0, 0.0, st.width, st.height],
                });
            }
        }
        if first.is_some_and(|n| n.eq_ignore_ascii_case(DOT_FAMILY)) {
            if let Some(d) = dotmatrix::layout(text, style.size, style.spacing) {
                return Ok(Shaped {
                    path: self.dots(&d.centres, d.radius)?,
                    size: (d.width, d.height),
                    ink: [0.0, 0.0, d.width, d.height],
                });
            }
        }
        let utf16: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: `utf16` outlives the layout; `outline` gets a layout of this factory.
        unsafe {
            let layout = self.spaced_layout(&utf16, style)?;
            self.outline(&layout)
        }
    }

    /// # Safety
    /// `utf16` must outlive the returned layout's use.
    unsafe fn spaced_layout(&self, utf16: &[u16], style: LineStyle) -> Result<IDWriteTextLayout> {
        let (family, fonts) = self.pick_family(style.family);
        let ui = families(style.family)
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case(UI_FAMILY));
        let weight = style.weight.clamp(1, 999);
        // SAFETY: DirectWrite calls on live objects; the caller keeps `utf16` alive.
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                &family,
                fonts,
                DWRITE_FONT_WEIGHT(i32::from(weight)),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.size.max(1.0),
                w!("en-us"),
            )?;
            let layout = self
                .dwrite
                .CreateTextLayout(utf16, &format, 16384.0, 4096.0)?;
            if ui || std::ptr::eq(fonts, &self.own_fonts) {
                weight_axis(&layout, f32::from(weight), utf16.len())?;
            }
            if ui {
                ui_line_box(&layout, style.size.max(1.0))?;
                self.tabular(&layout, utf16.len())?;
            }
            if style.spacing != 0.0 {
                let spaced: IDWriteTextLayout1 = layout.cast()?;
                spaced.SetCharacterSpacing(
                    0.0,
                    style.spacing,
                    0.0,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: utf16.len() as u32,
                    },
                )?;
            }
            Ok(layout)
        }
    }

    /// The first family of a comma-separated list that is available, the Pilox fonts folder
    /// before the system; `FALLBACK_FAMILY` when none is.
    fn pick_family(&self, list: &str) -> (HSTRING, &IDWriteFontCollection) {
        for name in families(list) {
            if name.eq_ignore_ascii_case(UI_FAMILY) {
                return (self.ui_family.clone(), &self.fonts);
            }
            let wanted = HSTRING::from(name);
            let p = PCWSTR(wanted.as_ptr());
            if has_family(&self.own_fonts, p) {
                return (wanted, &self.own_fonts);
            }
            if has_family(&self.fonts, p) {
                return (wanted, &self.fonts);
            }
        }
        (HSTRING::from(FALLBACK_FAMILY), &self.fonts)
    }

    /// Whether a family of that name can be used (bundled, user or system).
    fn available(&self, name: &str) -> bool {
        if name.eq_ignore_ascii_case(UI_FAMILY) {
            return true;
        }
        let wanted = HSTRING::from(name);
        let p = PCWSTR(wanted.as_ptr());
        has_family(&self.own_fonts, p) || has_family(&self.fonts, p)
    }

    /// The Direct2D factory paths are built with (the stroked tab icons share it).
    pub(super) fn factory(&self) -> &ID2D1Factory1 {
        &self.d2d
    }

    /// An open polyline through `points` (DIP), for strokes such as the sparklines.
    pub fn polyline(&self, points: &[(f32, f32)]) -> Result<CompositionPath> {
        // SAFETY: Direct2D calls on live objects; the sink is closed exactly once.
        unsafe {
            let geometry = self.d2d.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            if let Some((first, rest)) = points.split_first() {
                sink.BeginFigure(
                    Vector2 {
                        X: first.0,
                        Y: first.1,
                    },
                    windows::Win32::Graphics::Direct2D::Common::D2D1_FIGURE_BEGIN_HOLLOW,
                );
                for p in rest {
                    sink.AddLine(Vector2 { X: p.0, Y: p.1 });
                }
                sink.EndFigure(windows::Win32::Graphics::Direct2D::Common::D2D1_FIGURE_END_OPEN);
            }
            sink.Close()?;
            composition_path_from(&geometry.cast()?)
        }
    }

    /// One filled, closed polygon through `points` (the colour wheel's wedges).
    pub fn polygon(&self, points: &[(f32, f32)]) -> Result<CompositionPath> {
        use windows::Win32::Graphics::Direct2D::Common::{
            D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
        };
        // SAFETY: Direct2D calls on live objects; the sink is closed exactly once.
        unsafe {
            let geometry = self.d2d.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            if let Some((first, rest)) = points.split_first() {
                sink.BeginFigure(
                    Vector2 {
                        X: first.0,
                        Y: first.1,
                    },
                    D2D1_FIGURE_BEGIN_FILLED,
                );
                for p in rest {
                    sink.AddLine(Vector2 { X: p.0, Y: p.1 });
                }
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
            sink.Close()?;
            composition_path_from(&geometry.cast()?)
        }
    }

    /// Closed filled figures as one path, non-zero fill: overlapping figures merge, and a
    /// figure whose inner edge runs the other way keeps its hole (the stencil glyphs).
    pub fn figures(&self, figures: &[Vec<(f32, f32)>]) -> Result<CompositionPath> {
        use windows::Win32::Graphics::Direct2D::Common::{
            D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
        };
        // SAFETY: Direct2D calls on live objects; the sink is closed exactly once.
        unsafe {
            let geometry = self.d2d.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            for f in figures {
                let Some((first, rest)) = f.split_first() else {
                    continue;
                };
                sink.BeginFigure(
                    Vector2 {
                        X: first.0,
                        Y: first.1,
                    },
                    D2D1_FIGURE_BEGIN_FILLED,
                );
                for p in rest {
                    sink.AddLine(Vector2 { X: p.0, Y: p.1 });
                }
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
            sink.Close()?;
            composition_path_from(&geometry.cast()?)
        }
    }

    /// Filled round dots of radius `r` at `centres` (DIP) as one path: the LED face, pixel
    /// icons and LED bars. Each dot is two half-circle arcs, so it stays round at any scale.
    pub fn dots(&self, centres: &[(f32, f32)], r: f32) -> Result<CompositionPath> {
        use windows::Win32::Graphics::Direct2D::Common::{
            D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_SIZE_F,
        };
        use windows::Win32::Graphics::Direct2D::{
            D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_SWEEP_DIRECTION_CLOCKWISE,
        };
        let arc = |x: f32, y: f32| D2D1_ARC_SEGMENT {
            point: Vector2 { X: x, Y: y },
            size: D2D_SIZE_F {
                width: r,
                height: r,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        };
        // SAFETY: Direct2D calls on live objects; each arc segment outlives its AddArc call;
        // the sink is closed exactly once.
        unsafe {
            let geometry = self.d2d.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            // WINDING: dots never overlap, but a merged pair must not cancel out.
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            for &(x, y) in centres {
                sink.BeginFigure(Vector2 { X: x + r, Y: y }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddArc(&arc(x - r, y));
                sink.AddArc(&arc(x + r, y));
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
            sink.Close()?;
            composition_path_from(&geometry.cast()?)
        }
    }

    /// Filled axis-aligned rectangles (x, y, w, h) as one path: the Deck's QR modules.
    pub fn rects(&self, rects: &[(f32, f32, f32, f32)]) -> Result<CompositionPath> {
        use windows::Win32::Graphics::Direct2D::Common::{
            D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
        };
        // SAFETY: Direct2D calls on live objects; the sink is closed exactly once.
        unsafe {
            let geometry = self.d2d.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            for &(x, y, w, h) in rects {
                sink.BeginFigure(Vector2 { X: x, Y: y }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(Vector2 { X: x + w, Y: y });
                sink.AddLine(Vector2 { X: x + w, Y: y + h });
                sink.AddLine(Vector2 { X: x, Y: y + h });
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
            sink.Close()?;
            composition_path_from(&geometry.cast()?)
        }
    }

    /// Turns a finished layout into glyph outlines.
    ///
    /// # Safety
    /// `layout` must be a live layout created by `self.dwrite`.
    unsafe fn outline(&self, layout: &IDWriteTextLayout) -> Result<Shaped> {
        // SAFETY: as `outline_geometry`.
        unsafe {
            let (geometry, m) = self.outline_geometry(layout)?;
            let size = (
                m.widthIncludingTrailingWhitespace.max(0.0),
                m.height.max(0.0),
            );
            // An empty outline reports an inverted box: the layout box stands in.
            let b = geometry.GetBounds(None)?;
            let ink = if b.right > b.left && b.bottom > b.top {
                [b.left, b.top, b.right, b.bottom]
            } else {
                [0.0, 0.0, size.0, size.1]
            };
            Ok(Shaped {
                path: composition_path_from(&geometry.cast()?)?,
                size,
                ink,
            })
        }
    }

    /// # Safety
    /// `layout` must be a live layout created by `self.dwrite`.
    unsafe fn outline_geometry(
        &self,
        layout: &IDWriteTextLayout,
    ) -> Result<(ID2D1PathGeometry1, DWRITE_TEXT_METRICS)> {
        // SAFETY: DirectWrite and Direct2D calls on live objects; the sink is closed exactly
        // once after drawing.
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            let geometry = self.d2d.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            let simple: ID2D1SimplifiedGeometrySink = sink.cast()?;
            let renderer: IDWriteTextRenderer = Outliner { sink: simple }.into();
            layout.Draw(None, &renderer, 0.0, 0.0)?;
            sink.Close()?;
            Ok((geometry, m))
        }
    }
}

/// Sets the weight axis of a variable font for the whole layout: the bundled Quicksand has
/// named instances at 300, 400, 500 and 700 only, so SemiBold (600) and any weight between
/// exist only as axis values (Bahnschrift has no Medium). A font without the axis ignores it.
///
/// # Safety
/// `layout` must be a live layout of `len` UTF-16 units.
unsafe fn weight_axis(layout: &IDWriteTextLayout, weight: f32, len: usize) -> Result<()> {
    let l4: IDWriteTextLayout4 = layout.cast()?;
    // SAFETY: a live layout; the axis array lives for the call.
    unsafe {
        l4.SetFontAxisValues(
            &[DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                value: weight,
            }],
            DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: len as u32,
            },
        )
    }
}

/// Gives a line of the interface's face the box of `UI_LINE`. A line that is taller already
/// (another script, drawn by a taller fallback font) keeps its own box, so nothing is cut.
///
/// # Safety
/// `layout` must be a live layout.
unsafe fn ui_line_box(layout: &IDWriteTextLayout, size: f32) -> Result<()> {
    // SAFETY: a live layout and a live out-pointer.
    unsafe {
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        if m.height <= UI_LINE * size + 0.01 {
            layout.SetLineSpacing(
                DWRITE_LINE_SPACING_METHOD_UNIFORM,
                UI_LINE * size,
                UI_BASELINE * size,
            )?;
        }
        Ok(())
    }
}

/// Used when a widget names a family that is not installed.
const FALLBACK_FAMILY: &str = "Segoe UI Variable Display";

/// The family names of a font list such as "Anurati, Quicksand, Segoe UI", in order. Pure.
fn families(list: &str) -> impl Iterator<Item = &str> {
    list.split(',').map(str::trim).filter(|s| !s.is_empty())
}

/// The embedded Quicksand as a font set. One loader per shaper (the app has one shaper per
/// thread that draws), registered with the shared factory for the process lifetime.
fn bundled_set(dwrite: &IDWriteFactory) -> Result<IDWriteFontSet> {
    let f5: IDWriteFactory5 = dwrite.cast()?;
    let f6: IDWriteFactory6 = dwrite.cast()?;
    // SAFETY: DirectWrite calls on live objects; the font bytes are 'static. With a null owner
    // object the loader copies the data ("If ownerObject is NULL, the method makes a copy of
    // the font data", IDWriteInMemoryFontFileLoader docs); with any live owner it reads the
    // bytes in place, so the shared factory (alive for the process anyway) is the owner and
    // the 130 KB stay in the shared image instead of private bytes.
    unsafe {
        let loader = f5.CreateInMemoryFontFileLoader()?;
        f5.RegisterFontFileLoader(&loader)?;
        let file = loader.CreateInMemoryFontFileReference(
            &f5,
            QUICKSAND.as_ptr().cast(),
            QUICKSAND.len() as u32,
            dwrite,
        )?;
        // IDWriteFontSetBuilder1::AddFontFile lists a variable font's named instances
        // (Light..Bold) as separate fonts (tested below).
        let builder = f6.CreateFontSetBuilder()?;
        (*builder).AddFontFile(&file)?;
        builder.CreateFontSet()
    }
}

/// A collection of the bundled set plus the font files in `files` (unreadable ones skipped),
/// and how many files were accepted.
fn collection(
    dwrite: &IDWriteFactory,
    bundled: &IDWriteFontSet,
    files: &[std::path::PathBuf],
) -> Result<(IDWriteFontCollection, usize)> {
    let f5: IDWriteFactory5 = dwrite.cast()?;
    let f6: IDWriteFactory6 = dwrite.cast()?;
    // SAFETY: DirectWrite calls on live objects; each path string outlives its call.
    unsafe {
        let builder = f6.CreateFontSetBuilder()?;
        let mut added = 0;
        for f in files {
            let path = HSTRING::from(f.as_os_str());
            let Ok(file) = dwrite.CreateFontFileReference(&path, None) else {
                continue;
            };
            if (*builder).AddFontFile(&file).is_ok() {
                added += 1;
            }
        }
        builder.AddFontSet(bundled)?;
        let set = builder.CreateFontSet()?;
        Ok((f5.CreateFontCollectionFromFontSet(&set)?.cast()?, added))
    }
}

fn has_family(fonts: &IDWriteFontCollection, name: PCWSTR) -> bool {
    let (mut index, mut exists) = (0u32, BOOL(0));
    // SAFETY: out-pointers are live locals; `name` is a NUL-terminated wide string the caller
    // keeps alive for the call.
    unsafe { fonts.FindFamilyName(name, &mut index, &mut exists) }.is_ok() && exists.as_bool()
}

/// Receives glyph runs from `IDWriteTextLayout::Draw` and writes their outlines, moved to the
/// run's baseline origin, into one geometry sink. Lives only for one `shape` call on T0.
#[implement(IDWriteTextRenderer)]
struct Outliner {
    sink: ID2D1SimplifiedGeometrySink,
}

impl IDWritePixelSnapping_Impl for Outliner_Impl {
    /// Outlines are scaled by the compositor afterwards; snapping would distort them.
    fn IsPixelSnappingDisabled(&self, _ctx: *const core::ffi::c_void) -> Result<BOOL> {
        Ok(BOOL(1))
    }

    fn GetCurrentTransform(
        &self,
        _ctx: *const core::ffi::c_void,
        transform: *mut DWRITE_MATRIX,
    ) -> Result<()> {
        if transform.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: DirectWrite passes a writable matrix for the duration of the call.
        unsafe {
            *transform = DWRITE_MATRIX {
                m11: 1.0,
                m12: 0.0,
                m21: 0.0,
                m22: 1.0,
                dx: 0.0,
                dy: 0.0,
            };
        }
        Ok(())
    }

    fn GetPixelsPerDip(&self, _ctx: *const core::ffi::c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Outliner_Impl {
    fn DrawGlyphRun(
        &self,
        _ctx: *const core::ffi::c_void,
        x: f32,
        y: f32,
        _mode: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        _desc: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _effect: windows::core::Ref<windows::core::IUnknown>,
    ) -> Result<()> {
        if run.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: DirectWrite passes a valid glyph run for the duration of the call; its arrays
        // hold `glyphCount` entries.
        let run = unsafe { &*run };
        let Some(face) = run.fontFace.as_ref() else {
            return Ok(());
        };
        let offset: ID2D1SimplifiedGeometrySink = Offset {
            inner: self.sink.clone(),
            dx: x,
            dy: y,
        }
        .into();
        // SAFETY: as above; the sink outlives the call.
        unsafe {
            face.GetGlyphRunOutline(
                run.fontEmSize,
                run.glyphIndices,
                (!run.glyphAdvances.is_null()).then_some(run.glyphAdvances),
                (!run.glyphOffsets.is_null()).then_some(run.glyphOffsets),
                run.glyphCount,
                run.isSideways.as_bool(),
                run.bidiLevel % 2 == 1,
                &offset,
            )
        }
    }

    fn DrawUnderline(
        &self,
        _ctx: *const core::ffi::c_void,
        _x: f32,
        _y: f32,
        _u: *const DWRITE_UNDERLINE,
        _effect: windows::core::Ref<windows::core::IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    fn DrawStrikethrough(
        &self,
        _ctx: *const core::ffi::c_void,
        _x: f32,
        _y: f32,
        _s: *const DWRITE_STRIKETHROUGH,
        _effect: windows::core::Ref<windows::core::IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    fn DrawInlineObject(
        &self,
        _ctx: *const core::ffi::c_void,
        _x: f32,
        _y: f32,
        _object: windows::core::Ref<IDWriteInlineObject>,
        _sideways: BOOL,
        _rtl: BOOL,
        _effect: windows::core::Ref<windows::core::IUnknown>,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

/// Forwards outline figures to the real sink, translated by (dx, dy). The fill mode is set
/// once on the real sink before any figure, and the real sink is closed by the caller.
#[implement(ID2D1SimplifiedGeometrySink)]
struct Offset {
    inner: ID2D1SimplifiedGeometrySink,
    dx: f32,
    dy: f32,
}

impl Offset_Impl {
    fn mv(&self, p: &Vector2) -> Vector2 {
        Vector2 {
            X: p.X + self.dx,
            Y: p.Y + self.dy,
        }
    }
}

impl ID2D1SimplifiedGeometrySink_Impl for Offset_Impl {
    fn SetFillMode(&self, _mode: D2D1_FILL_MODE) {}

    fn SetSegmentFlags(&self, flags: D2D1_PATH_SEGMENT) {
        // SAFETY: forwarding to the live sink.
        unsafe { self.inner.SetSegmentFlags(flags) }
    }

    fn BeginFigure(&self, start: &Vector2, begin: D2D1_FIGURE_BEGIN) {
        // SAFETY: forwarding to the live sink.
        unsafe { self.inner.BeginFigure(self.mv(start), begin) }
    }

    fn AddLines(&self, points: *const Vector2, count: u32) {
        if points.is_null() || count == 0 {
            return;
        }
        // SAFETY: the caller passes `count` points, valid for the call.
        let src = unsafe { std::slice::from_raw_parts(points, count as usize) };
        let moved: Vec<Vector2> = src.iter().map(|p| self.mv(p)).collect();
        // SAFETY: forwarding to the live sink.
        unsafe { self.inner.AddLines(&moved) }
    }

    fn AddBeziers(&self, beziers: *const D2D1_BEZIER_SEGMENT, count: u32) {
        if beziers.is_null() || count == 0 {
            return;
        }
        // SAFETY: the caller passes `count` segments, valid for the call.
        let src = unsafe { std::slice::from_raw_parts(beziers, count as usize) };
        let moved: Vec<D2D1_BEZIER_SEGMENT> = src
            .iter()
            .map(|b| D2D1_BEZIER_SEGMENT {
                point1: self.mv(&b.point1),
                point2: self.mv(&b.point2),
                point3: self.mv(&b.point3),
            })
            .collect();
        // SAFETY: forwarding to the live sink.
        unsafe { self.inner.AddBeziers(&moved) }
    }

    fn EndFigure(&self, end: D2D1_FIGURE_END) {
        // SAFETY: forwarding to the live sink.
        unsafe { self.inner.EndFigure(end) }
    }

    fn Close(&self) -> Result<()> {
        Ok(())
    }
}

/// Default text styles of UI_SPEC §3.
pub mod styles {
    use super::{Face, Style};

    pub const PILL: Style = Style {
        face: Face::Text,
        size: 13.0,
        semibold: true,
        tabular: true,
    };
    pub const ICON: Style = Style {
        face: Face::Icons,
        size: 16.0,
        semibold: false,
        tabular: false,
    };

    /// Live lyric line in the pill (Step 8b): regular weight reads lighter than the clock.
    pub const LYRIC: Style = Style {
        face: Face::Text,
        size: 13.0,
        semibold: false,
        tabular: false,
    };
    pub const BODY: Style = Style {
        face: Face::Text,
        size: 13.0,
        semibold: false,
        tabular: false,
    };
    pub const TITLE: Style = Style {
        face: Face::Text,
        size: 13.0,
        semibold: true,
        tabular: false,
    };
    /// Music title (UI_SPEC §4: 15 semibold).
    pub const MEDIA_TITLE: Style = Style {
        face: Face::Text,
        size: 15.0,
        semibold: true,
        tabular: false,
    };
    /// Previous / next (filled glyphs, one optical size with play/pause).
    pub const TRANSPORT: Style = Style {
        face: Face::Icons,
        size: 17.0,
        semibold: false,
        tabular: false,
    };
    /// Play / pause glyph: one step above previous / next (the filled 28 DIP glyph of the first
    /// spec outweighed its neighbours).
    pub const PLAY: Style = Style {
        face: Face::Icons,
        size: 20.0,
        semibold: false,
        tabular: false,
    };
    /// Inline glyph next to 12 DIP text (volume row).
    pub const SMALL_ICON: Style = Style {
        face: Face::Icons,
        size: 12.0,
        semibold: false,
        tabular: false,
    };
    pub const TIME: Style = Style {
        face: Face::Text,
        size: 12.0,
        semibold: false,
        tabular: true,
    };
    pub const SECONDARY: Style = Style {
        face: Face::Text,
        size: 12.0,
        semibold: false,
        tabular: false,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct2D::{D2D1CreateFactory, D2D1_FACTORY_TYPE_MULTI_THREADED};

    fn shaper() -> TextShaper {
        // SAFETY: plain factory creation in a test.
        let d2d: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None) }.unwrap();
        TextShaper::new(&d2d).unwrap()
    }

    #[test]
    fn font_lists_split_in_order() {
        let v: Vec<&str> = families("Anurati, Quicksand ,,Segoe UI Variable Display").collect();
        assert_eq!(v, ["Anurati", "Quicksand", "Segoe UI Variable Display"]);
        assert_eq!(families("Bahnschrift").collect::<Vec<_>>(), ["Bahnschrift"]);
        assert_eq!(families(" , ").count(), 0);
        // A list whose first family is missing uses the next one that exists.
        let s = shaper();
        let (f, _) = s.pick_family("No Such Family 123, Segoe UI");
        assert_eq!(f.to_string(), "Segoe UI");
        let (f, _) = s.pick_family("No Such Family 123");
        assert_eq!(f.to_string(), FALLBACK_FAMILY);
    }

    #[test]
    fn a_line_too_long_ends_in_an_ellipsis_inside_its_room() {
        let s = shaper();
        let whole = s
            .shape("Notifications from every app", styles::BODY)
            .unwrap();
        assert_eq!(
            s.fit("Notifications from every app", styles::BODY, whole.size.0)
                .unwrap()
                .size,
            whole.size
        );
        let cut = s
            .fit("Notifications from every app", styles::BODY, 90.0)
            .unwrap();
        assert!(cut.size.0 <= 90.0 && cut.size.0 > 60.0, "{:?}", cut.size);
        let none = s.fit("Wide", styles::BODY, 1.0).unwrap();
        assert!(none.size.0 > 0.0, "the ellipsis alone");
    }

    #[test]
    fn text_has_a_plausible_layout_box() {
        let s = shaper();
        let a = s.shape("21:55", styles::PILL).unwrap();
        assert!(a.size.0 > 20.0 && a.size.0 < 60.0, "{:?}", a.size);
        assert!(a.size.1 > 13.0 && a.size.1 < 25.0, "{:?}", a.size);
        let b = s.shape("21:55", styles::MEDIA_TITLE).unwrap();
        assert!(
            b.size.0 > a.size.0,
            "15 DIP title is wider than the 13 DIP label"
        );
        // Tabular numerals: every digit string of equal length has equal width.
        let c = s.shape("11:11", styles::PILL).unwrap();
        assert!(
            (c.size.0 - a.size.0).abs() < 0.01,
            "{} vs {}",
            c.size.0,
            a.size.0
        );
        let e = s.shape("", styles::BODY).unwrap();
        assert_eq!(e.size.0, 0.0);
    }

    #[test]
    fn letter_spacing_widens_a_line_and_unknown_families_fall_back() {
        let s = shaper();
        let line = |family, spacing| LineStyle {
            family,
            size: 40.0,
            weight: 300,
            spacing,
        };
        let tight = s
            .shape_spaced("SATURDAY", line("Segoe UI Variable Display", 0.0))
            .unwrap();
        let wide = s
            .shape_spaced("SATURDAY", line("Segoe UI Variable Display", 20.0))
            .unwrap();
        // Eight glyphs, 20 DIP after each.
        assert!(
            (wide.size.0 - tight.size.0 - 160.0).abs() < 0.5,
            "{:?} {:?}",
            wide.size,
            tight.size
        );
        let missing = s
            .shape_spaced("SATURDAY", line("No Such Family 123", 0.0))
            .unwrap();
        assert!((missing.size.0 - tight.size.0).abs() < 0.01);
        assert_eq!(
            s.shape_spaced("", line("Georgia", 5.0)).unwrap().size.0,
            0.0
        );
    }

    #[test]
    fn user_font_files_are_usable_and_bad_ones_are_skipped() {
        let mut s = shaper();
        let windir = std::env::var_os("WINDIR").expect("WINDIR");
        let arial = std::path::Path::new(&windir)
            .join("Fonts")
            .join("arial.ttf");
        let files = [arial, std::path::PathBuf::from("Z:\\no\\such\\font.ttf")];
        assert_eq!(s.set_user_fonts(&files).unwrap(), 1);
        let line = |family| LineStyle {
            family,
            size: 40.0,
            weight: 400,
            spacing: 0.0,
        };
        // Found in the user set, in the system set, and in neither (fallback): all shape.
        for family in ["Arial", "Georgia", "No Such Family 123"] {
            assert!(s.shape_spaced("MONDAY", line(family)).unwrap().size.0 > 50.0);
        }
        assert_eq!(s.set_user_fonts(&[]).unwrap(), 0);
        assert!(s.shape_spaced("MONDAY", line("Arial")).unwrap().size.0 > 50.0);
    }

    #[test]
    fn bundled_quicksand_resolves_without_user_fonts() {
        let s = shaper();
        // The list's first family is the bundled one, found in the own set (not the system's,
        // where Quicksand is normally not installed) and never the fallback.
        let (f, fonts) = s.pick_family("Quicksand, Segoe UI Variable Display");
        assert_eq!(f.to_string(), "Quicksand");
        assert!(std::ptr::eq(fonts, &s.own_fonts));
        let line = |family, weight| LineStyle {
            family,
            size: 40.0,
            weight,
            spacing: 0.0,
        };
        let q = s.shape_spaced("MONDAY", line("Quicksand", 500)).unwrap();
        let seg = s
            .shape_spaced("MONDAY", line("Segoe UI Variable Display", 500))
            .unwrap();
        assert!(
            (q.size.0 - seg.size.0).abs() > 1.0,
            "{q:?} vs {seg:?}",
            q = q.size,
            seg = seg.size
        );
        // Ink grows with the weight axis, including SemiBold, which has no named instance.
        let ink = |weight| {
            let utf16: Vec<u16> = "MONDAY".encode_utf16().collect();
            // SAFETY: test-only; `utf16` outlives the layout; D2D area on a live geometry.
            unsafe {
                let layout = s.spaced_layout(&utf16, line("Quicksand", weight)).unwrap();
                let (g, _) = s.outline_geometry(&layout).unwrap();
                g.ComputeArea(None, 0.25).unwrap()
            }
        };
        let (medium, semi, bold) = (ink(500), ink(600), ink(700));
        assert!(medium < semi && semi < bold, "{medium} {semi} {bold}");
        // Named instances: Medium and Bold are real faces, not a simulated bold.
        for want in [500, 700] {
            // SAFETY: DirectWrite queries on live objects with live out-pointers.
            let (weight, sims) = unsafe {
                let (mut i, mut ok) = (0u32, BOOL(0));
                s.own_fonts
                    .FindFamilyName(w!("Quicksand"), &mut i, &mut ok)
                    .unwrap();
                assert!(ok.as_bool());
                let font = s
                    .own_fonts
                    .GetFontFamily(i)
                    .unwrap()
                    .GetFirstMatchingFont(
                        DWRITE_FONT_WEIGHT(want),
                        DWRITE_FONT_STRETCH_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                    )
                    .unwrap();
                (font.GetWeight().0, font.GetSimulations().0)
            };
            assert_eq!((weight, sims), (want, 0), "weight {want}");
        }

        // Still there with user fonts.
        let mut s = s;
        let windir = std::env::var_os("WINDIR").expect("WINDIR");
        let arial = std::path::Path::new(&windir)
            .join("Fonts")
            .join("arial.ttf");
        assert_eq!(s.set_user_fonts(&[arial]).unwrap(), 1);
        let (f, fonts) = s.pick_family("Quicksand");
        assert!(f == "Quicksand" && std::ptr::eq(fonts, &s.own_fonts));
    }

    #[test]
    fn the_stencil_face_draws_english_weekdays_and_falls_back() {
        let s = shaper();
        let line = |family| LineStyle {
            family,
            size: 53.0,
            weight: 300,
            spacing: 25.0,
        };
        let list = "Pilox Stencil, Quicksand, Segoe UI Variable Display";
        let st = s.shape_spaced("WEDNESDAY", line(list)).unwrap();
        let want = stencil::layout("WEDNESDAY", 53.0, 25.0).unwrap();
        assert_eq!(st.size, (want.width, want.height));
        // A weekday it cannot draw uses Quicksand (a font layout: taller than the cap height).
        let fr = s.shape_spaced("MERCREDI", line(list)).unwrap();
        let q = s.shape_spaced("MERCREDI", line("Quicksand")).unwrap();
        assert_eq!(fr.size, q.size);
        // Not first in the list: the font wins.
        let later = s
            .shape_spaced("MONDAY", line("Quicksand, Pilox Stencil"))
            .unwrap();
        assert_eq!(
            later.size,
            s.shape_spaced("MONDAY", line("Quicksand")).unwrap().size
        );
    }

    #[test]
    fn the_dot_face_draws_led_numerals_and_falls_back() {
        let s = shaper();
        let line = |family| LineStyle {
            family,
            size: 48.0,
            weight: 700,
            spacing: 0.0,
        };
        let list = "Pilox Dot, Quicksand";
        let d = s.shape_spaced("01:20", line(list)).unwrap();
        let want = dotmatrix::layout("01:20", 48.0, 0.0).unwrap();
        assert_eq!(d.size, (want.width, want.height));
        assert_eq!(d.ink, [0.0, 0.0, want.width, want.height]);
        // A character the face lacks: the next family draws the whole line.
        let other = s.shape_spaced("12\u{2022}3", line(list)).unwrap();
        let q = s.shape_spaced("12\u{2022}3", line("Quicksand")).unwrap();
        assert_eq!(other.size, q.size);
        // An empty line has no dots and no width, and still makes a path.
        assert_eq!(s.shape_spaced("", line(list)).unwrap().size.0, 0.0);
    }

    #[test]
    fn the_interface_face_keeps_the_line_box_the_views_were_placed_with() {
        let s = shaper();
        let line = |family, weight| LineStyle {
            family,
            size: 40.0,
            weight,
            spacing: 0.0,
        };
        let ui = s.shape_spaced("H", line(UI_FAMILY, 400)).unwrap();
        let old = s
            .shape_spaced("H", line("Segoe UI Variable Text", 400))
            .unwrap();
        // The same box and the same baseline (an H stands on it): no view moves its text.
        assert!(
            (ui.size.1 - old.size.1).abs() < 0.1,
            "{ui:?} {old:?}",
            ui = ui.size,
            old = old.size
        );
        assert!(
            (ui.ink[3] - old.ink[3]).abs() < 0.1,
            "{ui:?} {old:?}",
            ui = ui.ink,
            old = old.ink
        );
        // A clock that names the font itself keeps the font's own, lower box.
        let clock = s.shape_spaced("H", line("Bahnschrift", 400)).unwrap();
        assert!(clock.size.1 < ui.size.1);
        // `Face::Text` is the same face and box.
        let body = s.shape("H", styles::BODY).unwrap();
        assert!((body.size.1 - UI_LINE * styles::BODY.size).abs() < 0.01);
        assert_eq!(s.family(Face::Text).0, s.pick_family(UI_FAMILY).0);
        // A card's digits are tabular, so a ticking time holds its width.
        let w = |t| s.shape_spaced(t, line(UI_FAMILY, 500)).unwrap().size.0;
        assert!(
            (w("11:11") - w("08:58")).abs() < 0.01,
            "{} {}",
            w("11:11"),
            w("08:58")
        );
        // Bahnschrift has no U+2212 (the steppers' minus): another font draws the bar, wide and
        // flat, not the tall box of a missing character, and the line keeps its box.
        let minus = s.shape("\u{2212}", styles::BODY).unwrap();
        let [l, t, r, b] = minus.ink;
        assert!(r - l > 3.0 && b - t < 3.0, "{:?}", minus.ink);
        assert!((minus.size.1 - body.size.1).abs() < 0.01);
        // Medium has no named instance: the axis draws it between Regular and SemiBold.
        let ink = |weight| {
            let utf16: Vec<u16> = "MONDAY".encode_utf16().collect();
            // SAFETY: test-only; `utf16` outlives the layout; D2D area on a live geometry.
            unsafe {
                let layout = s.spaced_layout(&utf16, line(UI_FAMILY, weight)).unwrap();
                let (g, _) = s.outline_geometry(&layout).unwrap();
                g.ComputeArea(None, 0.25).unwrap()
            }
        };
        let (regular, medium, semi) = (ink(400), ink(500), ink(600));
        assert!(
            regular < medium && medium < semi,
            "{regular} {medium} {semi}"
        );
    }

    #[test]
    fn icon_glyphs_shape() {
        let s = shaper();
        let g = s.shape("\u{E80F}", styles::ICON).unwrap();
        assert!(g.size.0 > 10.0 && g.size.0 < 24.0, "{:?}", g.size);
    }
}
