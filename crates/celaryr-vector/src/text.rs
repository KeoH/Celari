//! Headless vector text layout and glyph outlining using `fontique` and `skrifa`.

use std::sync::{Mutex, OnceLock};

use celaryr_model::elements::{TextAlignment, TextElement};
use fontique::{Attributes, Blob, Collection, CollectionOptions, GenericFamily, QueryFamily, QueryStatus, SourceCache};
use kurbo::{BezPath, Point, Rect, Shape};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};

/// A single outlined character glyph placed in the [`TextElement`]'s local coordinate space.
#[derive(Debug, Clone)]
pub struct OutlinedGlyph {
    pub ch: char,
    pub path: BezPath,
}

struct FontRegistry {
    collection: Collection,
    source_cache: SourceCache,
}

impl FontRegistry {
    fn new() -> Self {
        Self {
            collection: Collection::new(CollectionOptions {
                shared: false,
                system_fonts: true,
            }),
            source_cache: SourceCache::default(),
        }
    }

    fn resolve_font(&mut self, requested_family: &str) -> Option<(Blob<u8>, u32)> {
        let trimmed = requested_family.trim();
        let mut query = self.collection.query(&mut self.source_cache);
        let generic = match trimmed.to_ascii_lowercase().as_str() {
            "serif" | "times" | "georgia" => GenericFamily::Serif,
            "mono" | "monospace" | "courier" | "consolas" => GenericFamily::Monospace,
            _ => GenericFamily::SansSerif,
        };

        if !trimmed.is_empty() {
            query.set_families([
                QueryFamily::Named(trimmed),
                QueryFamily::Generic(generic),
                QueryFamily::Generic(GenericFamily::SansSerif),
                QueryFamily::Generic(GenericFamily::Serif),
                QueryFamily::Generic(GenericFamily::Monospace),
            ]);
        } else {
            query.set_families([
                QueryFamily::Generic(GenericFamily::SansSerif),
                QueryFamily::Generic(GenericFamily::Serif),
                QueryFamily::Generic(GenericFamily::Monospace),
            ]);
        }
        query.set_attributes(Attributes::default());

        let mut found: Option<(Blob<u8>, u32)> = None;
        query.matches_with(|font| {
            found = Some((font.blob.clone(), font.index));
            QueryStatus::Stop
        });
        found
    }
}

fn font_registry() -> &'static Mutex<FontRegistry> {
    static REG: OnceLock<Mutex<FontRegistry>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(FontRegistry::new()))
}

struct KurboOutlinePen {
    path: BezPath,
    offset_x: f64,
    baseline_y: f64,
}

impl KurboOutlinePen {
    #[inline]
    fn pt(&self, x: f32, y: f32) -> Point {
        // Font outlines are Y-up; Celaryr stage coordinates are Y-down.
        Point::new(self.offset_x + f64::from(x), self.baseline_y - f64::from(y))
    }
}

impl OutlinePen for KurboOutlinePen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.pt(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.pt(x, y));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.path.quad_to(self.pt(cx0, cy0), self.pt(x, y));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.path
            .curve_to(self.pt(cx0, cy0), self.pt(cx1, cy1), self.pt(x, y));
    }

    fn close(&mut self) {
        self.path.close_path();
    }
}

fn fallback_glyph_path(ch: char, x: f64, baseline_y: f64, font_size: f64) -> (BezPath, f64) {
    let adv = if ch.is_whitespace() {
        font_size * 0.32
    } else {
        font_size * 0.56
    };
    let mut path = BezPath::new();
    if !ch.is_whitespace() {
        let h = font_size * 0.72;
        let w = font_size * 0.44;
        let rect = Rect::new(x, baseline_y - h, x + w, baseline_y);
        path.extend(rect.to_path(0.1).elements().iter().copied());
    }
    (path, adv)
}

fn measure_line_width(
    line: &str,
    font: Option<&FontRef<'_>>,
    font_size: f64,
) -> f64 {
    let Some(font_ref) = font else {
        return line
            .chars()
            .map(|c| if c.is_whitespace() { font_size * 0.32 } else { font_size * 0.56 })
            .sum();
    };
    let size = Size::new(font_size as f32);
    let charmap = font_ref.charmap();
    let gm = font_ref.glyph_metrics(size, LocationRef::default());
    line.chars()
        .map(|ch| {
            let gid = charmap.map(ch).unwrap_or_default();
            gm.advance_width(gid)
                .map(f64::from)
                .unwrap_or(font_size * 0.5)
        })
        .sum()
}

fn wrap_lines(text: &str, font: Option<&FontRef<'_>>, font_size: f64, max_width: Option<f64>) -> Vec<String> {
    let limit = max_width.filter(|w| w.is_finite() && *w > 1.0);
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        let Some(max_w) = limit else {
            out.push(raw_line.to_string());
            continue;
        };
        if raw_line.is_empty() || measure_line_width(raw_line, font, font_size) <= max_w {
            out.push(raw_line.to_string());
            continue;
        }
        let mut current = String::new();
        for word in raw_line.split_inclusive(' ') {
            let mut candidate = current.clone();
            candidate.push_str(word);
            let trimmed_w = measure_line_width(candidate.trim_end(), font, font_size);
            if !current.is_empty() && trimmed_w > max_w {
                out.push(current.trim_end().to_string());
                current = word.trim_start().to_string();
            } else {
                current = candidate;
            }
        }
        if !current.is_empty() {
            out.push(current.trim_end().to_string());
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Lays out `el` and returns one outlined [`BezPath`] per visible glyph in local coordinates.
pub fn layout_text_to_glyphs(el: &TextElement) -> Vec<OutlinedGlyph> {
    if el.text.is_empty() {
        return Vec::new();
    }
    let font_size = if el.font_size.is_finite() && el.font_size > 1.0 {
        el.font_size
    } else {
        16.0
    };

    let resolved = font_registry()
        .lock()
        .ok()
        .and_then(|mut reg| reg.resolve_font(&el.font_family));

    let font_bytes = resolved.as_ref().map(|(blob, idx)| (blob.as_ref(), *idx));
    let font_ref = font_bytes.and_then(|(bytes, idx)| FontRef::from_index(bytes, idx).ok());

    let size = Size::new(font_size as f32);
    let ascent = font_ref
        .as_ref()
        .map(|f| f64::from(f.metrics(size, LocationRef::default()).ascent))
        .filter(|a| a.is_finite() && *a > 0.0)
        .unwrap_or(font_size * 0.8);
    let line_height = font_size * 1.25;

    let lines = wrap_lines(&el.text, font_ref.as_ref(), font_size, el.max_width);
    let line_widths: Vec<f64> = lines
        .iter()
        .map(|l| measure_line_width(l, font_ref.as_ref(), font_size))
        .collect();
    let max_line_w = line_widths
        .iter()
        .copied()
        .fold(0.0_f64, f64::max)
        .max(el.max_width.unwrap_or(0.0));

    let mut glyphs = Vec::new();
    let outlines = font_ref.as_ref().map(|f| f.outline_glyphs());
    let charmap = font_ref.as_ref().map(|f| f.charmap());
    let glyph_metrics = font_ref
        .as_ref()
        .map(|f| f.glyph_metrics(size, LocationRef::default()));

    for (line_idx, line) in lines.iter().enumerate() {
        let lw = line_widths[line_idx];
        let start_x = match el.alignment {
            TextAlignment::Left => 0.0,
            TextAlignment::Center => (max_line_w - lw) * 0.5,
            TextAlignment::Right => max_line_w - lw,
        };
        let baseline_y = ascent + line_idx as f64 * line_height;
        let mut cursor_x = start_x;

        for ch in line.chars() {
            if let (Some(outlines), Some(charmap), Some(gm)) =
                (outlines.as_ref(), charmap.as_ref(), glyph_metrics.as_ref())
            {
                let gid = charmap.map(ch).unwrap_or_default();
                let adv = gm
                    .advance_width(gid)
                    .map(f64::from)
                    .unwrap_or(font_size * 0.5);
                if !ch.is_whitespace()
                    && let Some(glyph) = outlines.get(gid)
                {
                    let mut pen = KurboOutlinePen {
                        path: BezPath::new(),
                        offset_x: cursor_x,
                        baseline_y,
                    };
                    let settings = DrawSettings::unhinted(size, LocationRef::default());
                    if glyph.draw(settings, &mut pen).is_ok() && !pen.path.elements().is_empty() {
                        glyphs.push(OutlinedGlyph {
                            ch,
                            path: pen.path,
                        });
                    }
                }
                cursor_x += adv;
            } else {
                let (path, adv) = fallback_glyph_path(ch, cursor_x, baseline_y, font_size);
                if !path.elements().is_empty() {
                    glyphs.push(OutlinedGlyph { ch, path });
                }
                cursor_x += adv;
            }
        }
    }

    glyphs
}

/// Concatenates all outlined glyphs of `el` into a single compound [`BezPath`].
pub fn layout_text_to_path(el: &TextElement) -> BezPath {
    let mut combined = BezPath::new();
    for glyph in layout_text_to_glyphs(el) {
        combined.extend(glyph.path.elements().iter().copied());
    }
    combined
}

/// Returns sorted, unique system font family names discovered by `fontique`.
/// Falls back to `["Monospace", "Sans", "Serif"]` if no system fonts are available.
pub fn list_system_font_families() -> Vec<String> {
    let mut families: Vec<String> = font_registry()
        .lock()
        .map(|mut reg| {
            reg.collection
                .family_names()
                .map(|name| name.to_string())
                .filter(|name| !name.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();

    families.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
    families.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

    if families.is_empty() {
        return vec![
            "Monospace".to_string(),
            "Sans".to_string(),
            "Serif".to_string(),
        ];
    }
    families
}

/// Computes the local bounding box of `el` from its outlined glyphs.
pub fn text_local_bbox(el: &TextElement) -> Rect {
    let path = layout_text_to_path(el);
    if !path.elements().is_empty() {
        let bb = path.bounding_box();
        if bb.width() > 0.5 && bb.height() > 0.5 {
            return bb;
        }
    }
    let fs = if el.font_size.is_finite() && el.font_size > 1.0 {
        el.font_size
    } else {
        16.0
    };
    Rect::new(0.0, 0.0, fs * 0.6, fs)
}
