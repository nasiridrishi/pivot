//! Drawing with Direct2D, in units of 1/96 inch whatever the screen's scale.

use std::f32::consts::TAU;

use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1Brush, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{BOOL, HSTRING, Interface, Result, w};
use windows_numerics::Vector2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1. }
    }

    pub const fn fade(self, a: f32) -> Self {
        Self {
            a: self.a * a,
            ..self
        }
    }

    pub fn from_hue(hue: f32, saturation: f32, brightness: f32) -> Self {
        let part = |n: f32| {
            let k = (n + hue * 6.) % 6.;
            brightness - brightness * saturation * k.min(4. - k).clamp(0., 1.)
        };
        Self::new(part(5.), part(3.), part(1.))
    }

    fn raw(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(self, (x, y): (f32, f32)) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    pub fn center(self) -> (f32, f32) {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }

    fn raw(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.width,
            bottom: self.y + self.height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Font {
    Text,
    Bold,
    Icon,
}

/// Shared by the windows.
pub struct Tools {
    shapes: ID2D1Factory,
    letters: IDWriteFactory,
    round: ID2D1StrokeStyle,
    text: HSTRING,
    icons: HSTRING,
}

impl Tools {
    pub fn new() -> Result<Self> {
        // SAFETY: plain calls whose arguments are live.
        unsafe {
            let shapes: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let letters: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let round = shapes.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    miterLimit: 10.,
                    ..Default::default()
                },
                None,
            )?;
            // The first of each pair came with Windows 11.
            let text = first(&letters, "Segoe UI Variable Text", "Segoe UI")?;
            let icons = first(&letters, "Segoe Fluent Icons", "Segoe MDL2 Assets")?;
            Ok(Self {
                shapes,
                letters,
                round,
                text,
                icons,
            })
        }
    }

    fn layout(
        &self,
        text: &str,
        font: Font,
        size: f32,
        area: Area,
        align: Align,
        wraps: bool,
    ) -> Result<IDWriteTextLayout> {
        let (family, weight) = match font {
            Font::Text => (&self.text, 400),
            Font::Bold => (&self.text, 600),
            Font::Icon => (&self.icons, 400),
        };
        // SAFETY: plain calls whose arguments are live.
        unsafe {
            let format = self.letters.CreateTextFormat(
                family,
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            format.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            if wraps {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            } else {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            }
            let text: Vec<u16> = text.encode_utf16().collect();
            self.letters
                .CreateTextLayout(&text, &format, area.width, area.height)
        }
    }

    /// The height that the text takes when it is broken into lines of the width.
    pub fn height(&self, text: &str, size: f32, width: f32) -> f32 {
        let area = Area::new(0., 0., width, 1000.);
        let layout = self.layout(text, Font::Text, size, area, Align::Left, true);
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: the record is live.
        match layout.and_then(|layout| unsafe { layout.GetMetrics(&mut metrics) }) {
            Ok(()) => metrics.height.ceil(),
            Err(_) => size * 1.4,
        }
    }

    pub fn width(&self, text: &str, font: Font, size: f32) -> f32 {
        let area = Area::new(0., 0., 1000., 100.);
        let layout = self.layout(text, font, size, area, Align::Left, false);
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: the record is live.
        match layout.and_then(|layout| unsafe { layout.GetMetrics(&mut metrics) }) {
            Ok(()) => metrics.width.ceil(),
            Err(_) => size * text.len() as f32,
        }
    }
}

fn first(letters: &IDWriteFactory, wanted: &str, other: &str) -> Result<HSTRING> {
    let mut fonts = None;
    let (mut index, mut exists) = (0, BOOL(0));
    let wanted = HSTRING::from(wanted);
    // SAFETY: the out-values and the name are live.
    unsafe {
        letters.GetSystemFontCollection(&mut fonts, false)?;
        if let Some(fonts) = fonts {
            fonts.FindFamilyName(&wanted, &mut index, &mut exists)?;
        }
    }
    Ok(if exists.as_bool() {
        wanted
    } else {
        other.into()
    })
}

/// What one window is drawn on.
pub struct Canvas {
    window: HWND,
    target: Option<ID2D1HwndRenderTarget>,
}

impl Canvas {
    pub fn new(window: HWND) -> Self {
        Self {
            window,
            target: None,
        }
    }

    /// Clears the window and has `draw` fill it.
    pub fn draw(&mut self, tools: &Tools, dpi: u32, draw: impl FnOnce(&Pen)) -> Result<()> {
        let mut client = RECT::default();
        // SAFETY: the window is open and the arguments are live. What is drawn between
        // `BeginDraw` and `EndDraw` is on the same thread.
        unsafe {
            GetClientRect(self.window, &mut client)?;
            let size = D2D_SIZE_U {
                width: client.right as u32,
                height: client.bottom as u32,
            };
            let target = match self.target.take() {
                Some(target) => {
                    if target.GetPixelSize() != size {
                        target.Resize(&size)?;
                    }
                    target
                }
                None => tools.shapes.CreateHwndRenderTarget(
                    &D2D1_RENDER_TARGET_PROPERTIES {
                        pixelFormat: PIXELS,
                        ..Default::default()
                    },
                    &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                        hwnd: self.window,
                        pixelSize: size,
                        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                    },
                )?,
            };
            target.SetDpi(dpi as f32, dpi as f32);
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F::default()));
            draw(&Pen {
                tools,
                target: &target,
                scale: dpi as f32 / 96.,
            });
            match target.EndDraw(None, None) {
                // The graphics card was reset. The next time makes a new target.
                Err(error) if error.code() == D2DERR_RECREATE_TARGET => return Ok(()),
                other => other?,
            }
            self.target = Some(target);
        }
        Ok(())
    }
}

const PIXELS: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT {
    format: DXGI_FORMAT_B8G8R8A8_UNORM,
    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
};

/// Draws while a window is being filled. What cannot be drawn is left out: a missing mark is
/// better than no panel.
pub struct Pen<'a> {
    pub tools: &'a Tools,
    target: &'a ID2D1HwndRenderTarget,
    scale: f32,
}

impl Pen<'_> {
    fn brush(&self, color: Color) -> Result<ID2D1Brush> {
        // SAFETY: the color is live.
        unsafe {
            self.target
                .CreateSolidColorBrush(&color.raw(), None)?
                .cast()
        }
    }

    pub fn fill(&self, area: Area, radius: f32, color: Color) {
        let shape = D2D1_ROUNDED_RECT {
            rect: area.raw(),
            radiusX: radius,
            radiusY: radius,
        };
        if let Ok(brush) = self.brush(color) {
            // SAFETY: the arguments are live.
            unsafe { self.target.FillRoundedRectangle(&shape, &brush) };
        }
    }

    pub fn dot(&self, (x, y): (f32, f32), radius: f32, color: Color) {
        let shape = D2D1_ELLIPSE {
            point: Vector2 { X: x, Y: y },
            radiusX: radius,
            radiusY: radius,
        };
        if let Ok(brush) = self.brush(color) {
            // SAFETY: the arguments are live.
            unsafe { self.target.FillEllipse(&shape, &brush) };
        }
    }

    /// One line, in the middle of the area's height.
    pub fn text(&self, text: &str, font: Font, size: f32, area: Area, align: Align, color: Color) {
        self.lay(text, font, size, area, align, false, color);
    }

    /// Broken into lines, from the top of the area.
    pub fn paragraph(&self, text: &str, size: f32, area: Area, color: Color) {
        self.lay(text, Font::Text, size, area, Align::Left, true, color);
    }

    #[allow(clippy::too_many_arguments)]
    fn lay(
        &self,
        text: &str,
        font: Font,
        size: f32,
        area: Area,
        align: Align,
        wraps: bool,
        color: Color,
    ) {
        let layout = self.tools.layout(text, font, size, area, align, wraps);
        if let (Ok(layout), Ok(brush)) = (layout, self.brush(color)) {
            let at = Vector2 {
                X: area.x,
                Y: area.y,
            };
            // SAFETY: the arguments are live.
            unsafe {
                self.target
                    .DrawTextLayout(at, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
    }

    pub fn icon(&self, icon: char, size: f32, area: Area, color: Color) {
        let text = icon.to_string();
        self.text(&text, Font::Icon, size, area, Align::Center, color);
    }

    /// A light that runs around, brightest at `turn`, from 0 to 1; or a plain ring without it.
    pub fn ring(&self, (x, y): (f32, f32), radius: f32, turn: Option<f32>, color: Color) {
        let side = ((radius + 2.) * 2. * self.scale).ceil() as usize;
        let pixels = ring_pixels(side, radius * self.scale, 1.8 * self.scale, turn, color);
        let size = D2D_SIZE_U {
            width: side as u32,
            height: side as u32,
        };
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: PIXELS,
            dpiX: 96. * self.scale,
            dpiY: 96. * self.scale,
        };
        let half = side as f32 / 2. / self.scale;
        // Whole pixels, or Windows would blur it.
        let whole = |v: f32| (v * self.scale).round() / self.scale;
        let area = Area::new(whole(x - half), whole(y - half), half * 2., half * 2.);
        // SAFETY: the pixels are live and `side` rows of `side` times four bytes.
        unsafe {
            let bitmap = self.target.CreateBitmap(
                size,
                Some(pixels.as_ptr().cast()),
                side as u32 * 4,
                &properties,
            );
            if let Ok(bitmap) = bitmap {
                self.target.DrawBitmap(
                    &bitmap,
                    Some(&area.raw()),
                    1.,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }

    /// A magic wand of 15 units with its stars, in one color or blended from two.
    pub fn wand(&self, (x, y): (f32, f32), colors: &[Color]) {
        let Ok(brush) = self.blend((x - 7.5, y - 7.5), (x + 7.5, y + 7.5), colors) else {
            return;
        };
        let (from, to) = (
            Vector2 {
                X: x - 2.2,
                Y: y - 1.8,
            },
            Vector2 {
                X: x + 6.6,
                Y: y + 7.,
            },
        );
        // SAFETY: the arguments are live.
        unsafe {
            self.target
                .DrawLine(from, to, &brush, 2.4, &self.tools.round);
        }
        for (dx, dy, radius) in [(3.6, -5.2, 3.8), (-6., 1.4, 2.8), (-2.6, 6.4, 2.)] {
            // A star that cannot be made is left out.
            let _ = self.star((x + dx, y + dy), radius, &brush);
        }
    }

    fn star(&self, (x, y): (f32, f32), radius: f32, brush: &ID2D1Brush) -> Result<()> {
        let at = |dx: f32, dy: f32| Vector2 {
            X: x + dx * radius,
            Y: y + dy * radius,
        };
        // SAFETY: the arguments are live, and the shape is closed before it is used.
        unsafe {
            let shape = self.tools.shapes.CreatePathGeometry()?;
            let sink = shape.Open()?;
            sink.BeginFigure(at(0., -1.), D2D1_FIGURE_BEGIN_FILLED);
            for (dx, dy, cx, cy) in [
                (1., 0., 0.14, -0.14),
                (0., 1., 0.14, 0.14),
                (-1., 0., -0.14, 0.14),
                (0., -1., -0.14, -0.14),
            ] {
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                    point1: at(cx, cy),
                    point2: at(dx, dy),
                });
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            self.target.FillGeometry(&shape, brush, None);
        }
        Ok(())
    }

    fn blend(&self, from: (f32, f32), to: (f32, f32), colors: &[Color]) -> Result<ID2D1Brush> {
        let last = (colors.len().max(2) - 1) as f32;
        let stops: Vec<D2D1_GRADIENT_STOP> = colors
            .iter()
            .enumerate()
            .map(|(place, color)| D2D1_GRADIENT_STOP {
                position: place as f32 / last,
                color: color.raw(),
            })
            .collect();
        // SAFETY: the arguments are live.
        unsafe {
            let stops = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 {
                    X: from.0,
                    Y: from.1,
                },
                endPoint: Vector2 { X: to.0, Y: to.1 },
            };
            self.target
                .CreateLinearGradientBrush(&line, None, &stops)?
                .cast()
        }
    }
}

/// Direct2D has no gradient that goes around, so each pixel is worked out here.
fn ring_pixels(side: usize, radius: f32, width: f32, turn: Option<f32>, color: Color) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(side * side * 4);
    let middle = side as f32 / 2.;
    for row in 0..side {
        for column in 0..side {
            let (dx, dy) = (column as f32 + 0.5 - middle, row as f32 + 0.5 - middle);
            let off = (dx.hypot(dy) - radius).abs();
            let covered = (width / 2. + 0.5 - off).clamp(0., 1.);
            let light = turn.map_or(0.6, |turn| {
                light((dy.atan2(dx) / TAU - turn).rem_euclid(1.))
            });
            let alpha = covered * light * color.a;
            for part in [color.b, color.g, color.r, 1.] {
                pixels.push((part * alpha * 255.).round() as u8);
            }
        }
    }
    pixels
}

/// How bright the ring is at a place along the light's tail, over the faint ring under it.
fn light(place: f32) -> f32 {
    let between = |from: f32, to: f32| ((place - from) / (to - from)).clamp(0., 1.);
    let tail = 0.5 * between(0.1, 0.6) + 0.5 * between(0.6, 0.97);
    let tail = tail * (1. - between(0.97, 1.));
    tail + 0.2 * (1. - tail)
}
