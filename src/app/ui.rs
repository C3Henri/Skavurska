use windows::core::{w, Interface, Result, HSTRING};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub fn rc(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub fn has(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.1 >= self.y && p.0 < self.x + self.w && p.1 < self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    Icon,
    Title,
    Heavy,
    Body,
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

fn color(c: u32, a: f32) -> D2D1_COLOR_F {
    let f = |s: u32| (c >> s & 255) as f32 / 255.0;
    D2D1_COLOR_F {
        r: f(16),
        g: f(8),
        b: f(0),
        a,
    }
}

pub struct Canvas {
    pub ctx: ID2D1DeviceContext,
    factory: ID2D1Factory1,
    write: IDWriteFactory5,
    fonts: IDWriteFontCollection1,
    _loader: IDWriteInMemoryFontFileLoader,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
}

pub struct MessageLayout<'a> {
    layout: Option<IDWriteTextLayout>,
    message: &'a crate::msn::Message,
    pub height: f32,
}

impl MessageLayout<'_> {
    pub unsafe fn draw(
        &self,
        c: &Canvas,
        x: f32,
        y: f32,
        color: u32,
        mut icon: impl FnMut(usize, Rect),
    ) {
        let Some(l) = &self.layout else { return };
        c.ctx.DrawTextLayout(
            v(x, y),
            l,
            c.ink(color),
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        );
        for &(pos, i) in &self.message.icons {
            let (mut left, mut top) = (0., 0.);
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            if l.HitTestTextPosition(pos, false, &mut left, &mut top, &mut hit)
                .is_ok()
            {
                icon(
                    i,
                    rc(
                        (x + hit.left + (hit.width - 20.) / 2.).round(),
                        (y + hit.top + (hit.height - 20.) / 2.).round(),
                        20.,
                        20.,
                    ),
                );
            }
        }
    }
}

impl Canvas {
    pub unsafe fn message<'a>(
        &self,
        message: &'a crate::msn::Message,
        w: f32,
    ) -> MessageLayout<'a> {
        let layout = self.layout(&message.text, Face::Body, 15., w);
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Some(l) = &layout {
            if !message.icons.is_empty() {
                let _ = l.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 24., 17.);
                if let Ok(spaced) = l.cast::<IDWriteTextLayout1>() {
                    for &(pos, _) in &message.icons {
                        let range = DWRITE_TEXT_RANGE {
                            startPosition: pos,
                            length: 1,
                        };
                        let _ = spaced.SetCharacterSpacing(0., 0., 22., range);
                    }
                }
            }
            let _ = l.GetMetrics(&mut m);
        }
        MessageLayout {
            layout,
            message,
            height: m.height,
        }
    }

    pub unsafe fn new(dxgi: &IDXGIDevice) -> Result<Self> {
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let ctx = factory
            .CreateDevice(dxgi)?
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let write: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
        let loader = write.CreateInMemoryFontFileLoader()?;
        write.RegisterFontFileLoader(&loader)?;
        let set = write.CreateFontSetBuilder()?;
        for font in [
            &include_bytes!("../../assets/Archivo.ttf")[..],
            &include_bytes!("../../assets/LondrinaSolid-Black.ttf")[..],
        ] {
            let file = loader.CreateInMemoryFontFileReference(
                &write,
                font.as_ptr() as _,
                font.len() as u32,
                None::<&windows::core::IUnknown>,
            )?;
            set.AddFontFile(&file)?;
        }
        let fonts = write.CreateFontCollectionFromFontSet(&set.CreateFontSet()?)?;
        let brush = ctx.CreateSolidColorBrush(&color(0, 1.0), None)?;
        let round = factory.cast::<ID2D1Factory>()?.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            },
            None,
        )?;
        Ok(Self {
            ctx,
            factory,
            write,
            fonts,
            _loader: loader,
            brush,
            round,
        })
    }

    pub unsafe fn begin(&self, scale: f32) {
        self.ctx.BeginDraw();
        self.ctx.SetTransform(&Matrix3x2::scale(scale, scale));
    }

    pub unsafe fn end(&self) -> Result<()> {
        self.ctx.EndDraw(None, None)
    }

    pub unsafe fn ink(&self, c: u32) -> &ID2D1SolidColorBrush {
        self.brush.SetColor(&color(c, 1.0));
        &self.brush
    }

    pub unsafe fn clear(&self, c: u32) {
        self.ctx.Clear(Some(&color(c, 1.0)));
    }

    pub unsafe fn shade(&self, r: Rect, c: u32, alpha: f32) {
        self.brush.SetColor(&color(c, alpha));
        self.ctx.FillRectangle(&r.d2d(), &self.brush);
    }

    fn rr(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
        let k = radius.min(r.h / 2.0).min(r.w / 2.0);
        D2D1_ROUNDED_RECT {
            rect: r.d2d(),
            radiusX: k,
            radiusY: k,
        }
    }

    pub unsafe fn fill(&self, r: Rect, radius: f32, c: u32) {
        self.ctx
            .FillRoundedRectangle(&Self::rr(r, radius), self.ink(c));
    }

    pub unsafe fn stroke(&self, r: Rect, radius: f32, c: u32, w: f32) {
        self.ctx
            .DrawRoundedRectangle(&Self::rr(r, radius), self.ink(c), w, None);
    }

    pub unsafe fn oval(&self, x: f32, y: f32, rx: f32, ry: f32, c: u32) {
        self.ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: v(x, y),
                radiusX: rx,
                radiusY: ry,
            },
            self.ink(c),
        );
    }

    pub unsafe fn shape(&self, pts: &[(f32, f32)], closed: bool) -> Option<ID2D1PathGeometry1> {
        let g = self.factory.CreatePathGeometry().ok()?;
        let s = g.Open().ok()?;
        s.BeginFigure(
            v(pts[0].0, pts[0].1),
            if closed {
                D2D1_FIGURE_BEGIN_FILLED
            } else {
                D2D1_FIGURE_BEGIN_HOLLOW
            },
        );
        for p in &pts[1..] {
            s.AddLine(v(p.0, p.1));
        }
        s.EndFigure(if closed {
            D2D1_FIGURE_END_CLOSED
        } else {
            D2D1_FIGURE_END_OPEN
        });
        s.Close().ok()?;
        Some(g)
    }

    pub unsafe fn poly(&self, pts: &[(f32, f32)], c: u32) {
        if let Some(g) = self.shape(pts, true) {
            self.ctx.FillGeometry(&g, self.ink(c), None::<&ID2D1Brush>);
        }
    }

    pub unsafe fn line(&self, pts: &[(f32, f32)], c: u32, w: f32) {
        if let Some(g) = self.shape(pts, false) {
            self.ctx.DrawGeometry(&g, self.ink(c), w, &self.round);
        }
    }

    pub unsafe fn layout(
        &self,
        s: &str,
        face: Face,
        size: f32,
        w: f32,
    ) -> Option<IDWriteTextLayout> {
        let (name, weight) = match face {
            Face::Icon => (w!("Segoe MDL2 Assets"), DWRITE_FONT_WEIGHT_NORMAL),
            Face::Heavy => (w!("Archivo"), DWRITE_FONT_WEIGHT_BLACK),
            Face::Title => (w!("Londrina Solid"), DWRITE_FONT_WEIGHT_BLACK),
            Face::Body => (w!("Archivo"), DWRITE_FONT_WEIGHT_SEMI_BOLD),
        };
        let f = if matches!(face, Face::Icon) {
            self.write
                .CreateTextFormat(
                    name,
                    None::<&IDWriteFontCollection>,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("pt-BR"),
                )
                .ok()?
        } else {
            self.write
                .CreateTextFormat(
                    name,
                    &self.fonts,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("pt-BR"),
                )
                .ok()?
        };
        let l = self
            .write
            .CreateTextLayout(&HSTRING::from(s), &f, w, 1000.0)
            .ok()?;
        if w > 5000.0 {
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        Some(l)
    }

    pub unsafe fn width(&self, s: &str, face: Face, size: f32) -> f32 {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Some(l) = self.layout(s, face, size, 9000.0) {
            let _ = l.GetMetrics(&mut m);
        }
        m.widthIncludingTrailingWhitespace
    }

    pub unsafe fn text(&self, s: &str, face: Face, size: f32, x: f32, y: f32, c: u32) {
        if let Some(l) = self.layout(s, face, size, 9000.0) {
            self.ctx.DrawTextLayout(
                v(x, y),
                &l,
                self.ink(c),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    pub unsafe fn para(&self, s: &str, size: f32, r: Rect, c: u32) {
        if let Some(l) = self.layout(s, Face::Body, size, r.w + 1.0) {
            self.ctx.DrawTextLayout(
                v(r.x, r.y),
                &l,
                self.ink(c),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    pub unsafe fn clip(&self, r: Rect) {
        self.ctx
            .PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED);
    }

    pub unsafe fn unclip(&self) {
        self.ctx.PopAxisAlignedClip();
    }

    pub unsafe fn bitmap(&self, size: (u32, u32), px: &[u8]) -> Option<ID2D1Bitmap1> {
        self.image(size, px, D2D1_ALPHA_MODE_PREMULTIPLIED)
    }

    pub unsafe fn opaque(&self, size: (u32, u32), px: &[u8]) -> Option<ID2D1Bitmap1> {
        self.image(size, px, D2D1_ALPHA_MODE_IGNORE)
    }

    unsafe fn image(
        &self,
        size: (u32, u32),
        px: &[u8],
        alpha: D2D1_ALPHA_MODE,
    ) -> Option<ID2D1Bitmap1> {
        let p = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: alpha,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        self.ctx
            .CreateBitmap(
                D2D_SIZE_U {
                    width: size.0,
                    height: size.1,
                },
                Some(px.as_ptr() as _),
                size.0 * 4,
                &p,
            )
            .ok()
    }

    pub unsafe fn picture(&self, b: &ID2D1Bitmap1, r: Rect) {
        self.ctx.DrawBitmap(
            b,
            Some(&r.d2d()),
            1.0,
            D2D1_INTERPOLATION_MODE_LINEAR,
            None,
            None,
        );
    }

    pub unsafe fn disc(&self, b: &ID2D1Bitmap1, x: f32, y: f32, r: f32) {
        self.round(b, rc(x - r, y - r, r * 2.0, r * 2.0), x, y, r)
    }

    // A imagem ocupa `at`; aparece só o que cai no círculo.
    pub unsafe fn round(&self, b: &ID2D1Bitmap1, at: Rect, x: f32, y: f32, r: f32) {
        let size = b.GetSize();
        let scale = Matrix3x2::scale(at.w / size.width, at.h / size.height)
            * Matrix3x2::translation(at.x, at.y);
        let look = D2D1_BRUSH_PROPERTIES {
            opacity: 1.0,
            transform: scale,
        };
        let smooth = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
            ..Default::default()
        };
        if let Ok(brush) = self.ctx.CreateBitmapBrush(b, Some(&smooth), Some(&look)) {
            let e = D2D1_ELLIPSE {
                point: v(x, y),
                radiusX: r,
                radiusY: r,
            };
            self.ctx.FillEllipse(&e, &brush);
        }
    }

    pub unsafe fn center(&self, s: &str, face: Face, size: f32, r: Rect, c: u32) {
        if let Some(l) = self.layout(s, face, size, 9000.0) {
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = l.GetMetrics(&mut m);
            let at = v(r.x + (r.w - m.width) / 2.0, r.y + (r.h - m.height) / 2.0);
            self.ctx.DrawTextLayout(
                at,
                &l,
                self.ink(c),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }
}
