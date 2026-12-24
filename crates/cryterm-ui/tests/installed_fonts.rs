use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use cryterm_ui::{InstalledFonts, TERMINAL_FONT};
use gpui_kit::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, NoopTextSystem,
    Pixels, PlatformTextSystem, RenderGlyphParams, Result, Size, TestAppContext, TestDispatcher,
    TextRenderingMode, size,
};

/// The family at each index has the ID of that index.
const FAMILIES: [&str; 6] = ["Text", "Broken", "Code", "Symbols", "Almost", "Arial"];

/// A device with the first ones of [`FAMILIES`], which the platform of tests lacks.
struct Fonts {
    count: usize,
    measured: AtomicUsize,
}

impl PlatformTextSystem for Fonts {
    fn all_font_names(&self) -> Vec<String> {
        let families = FAMILIES[..self.count].iter();
        families.map(|family| (*family).to_owned()).collect()
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        let mut families = FAMILIES[..self.count].iter();
        let id = families.position(|family| font.family == *family && *family != "Broken");
        let id = id.ok_or_else(|| std::io::Error::other("this font does not load"))?;
        Ok(FontId(id))
    }

    fn glyph_for_char(&self, font_id: FontId, character: char) -> Option<GlyphId> {
        let has_letters = FAMILIES.get(font_id.0) != Some(&"Symbols");
        has_letters.then_some(GlyphId(character.into()))
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.measured.fetch_add(1, Ordering::Relaxed);
        let width = match (FAMILIES.get(font_id.0), char::from_u32(glyph_id.0)) {
            (Some(&("Text" | "Arial")), Some('i')) => 250.,
            (Some(&"Text"), Some('W')) => 900.,
            (Some(&"Almost"), Some('0')) => 601.,
            _ => 600.,
        };
        Ok(size(width, 0.))
    }

    fn add_fonts(&self, _: Vec<Cow<'static, [u8]>>) -> Result<()> {
        Ok(())
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        NoopTextSystem.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(font_id, glyph_id)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        NoopTextSystem.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        NoopTextSystem.rasterize_glyph(params, bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        NoopTextSystem.layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(&self, font_id: FontId, size: Pixels) -> TextRenderingMode {
        NoopTextSystem.recommended_rendering_mode(font_id, size)
    }
}

fn device_with(count: usize) -> (Arc<Fonts>, TestAppContext) {
    let measured = AtomicUsize::new(0);
    let fonts = Arc::new(Fonts { count, measured });
    let cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, fonts.clone());
    cx.update(cryterm_ui::init);
    (fonts, cx)
}

/// GPUI would end the app over the broken one.
#[test]
fn measures_nothing_if_no_font_can_take_the_place_of_a_broken_one() {
    let (_, cx) = device_with(FAMILIES.len() - 1);
    let task = cx.update(|cx| cx.global::<InstalledFonts>().fixed_width(cx));
    assert!(cx.foreground_executor().block_test(task).is_empty());
}

#[test]
fn finds_the_fonts_with_a_fixed_width_once() {
    let (fonts, cx) = device_with(FAMILIES.len());
    let fixed_width = || {
        let task = cx.update(|cx| cx.global::<InstalledFonts>().fixed_width(cx));
        cx.foreground_executor().block_test(task)
    };

    assert_eq!(fixed_width(), ["Code"]);
    let measured = fonts.measured.load(Ordering::Relaxed);
    assert_eq!(fixed_width(), ["Code"]);
    assert_eq!(fonts.measured.load(Ordering::Relaxed), measured);

    cx.update(|cx| {
        let installed = cx.global::<InstalledFonts>();
        // One without a fixed width is still there.
        for family in ["Code", "Text", TERMINAL_FONT] {
            assert!(installed.has(family), "{family}");
        }
        assert!(!installed.has("Fira Code"));
    });
}
