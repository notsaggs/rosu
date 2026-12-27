//! A small 2D drawing layer over Direct2D.
//!
//! Frames go to a DirectComposition swap chain with premultiplied alpha, which is what lets the
//! desktop show through with true per-pixel transparency.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{BOOL, Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const WHITE: Color = rgb(0xffffff);
pub const BLACK: Color = rgb(0x000000);

pub const fn rgb(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes();
    Color { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
}

impl Color {
    pub const fn alpha(self, a: f32) -> Self {
        Self { a: self.a * a, ..self }
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Self {
            r: l(self.r, other.r),
            g: l(self.g, other.g),
            b: l(self.b, other.b),
            a: l(self.a, other.a),
        }
    }

    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.r, g: self.g, b: self.b, a: self.a }
    }

    fn key(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a].map(|c| (c * 255.0).round() as u8)
    }
}

impl From<[u8; 4]> for Color {
    fn from(c: [u8; 4]) -> Self {
        let [r, g, b, a] = c.map(|v| f32::from(v) / 255.0);
        Self { r, g, b, a }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn center(self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn contains(self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Shrinks every side; negative values grow the rectangle.
    pub fn inset(self, by: f32) -> Self {
        rect(self.x + by, self.y + by, self.w - by * 2.0, self.h - by * 2.0)
    }

    pub fn inset_x(self, by: f32) -> Self {
        rect(self.x + by, self.y, self.w - by * 2.0, self.h)
    }

    fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

/// What to paint a shape with.
#[derive(Clone, Copy)]
pub enum Paint {
    Solid(Color),
    /// Start point, end point, start colour, end colour.
    Linear((f32, f32), (f32, f32), Color, Color),
    /// Start point, end point and up to four (position, colour) stops.
    Stops((f32, f32), (f32, f32), [(f32, Color); 4]),
    /// Centre, radius, centre colour, edge colour.
    Radial((f32, f32), f32, Color, Color),
}

impl From<Color> for Paint {
    fn from(c: Color) -> Self {
        Self::Solid(c)
    }
}

pub fn vertical(r: Rect, top: Color, bottom: Color) -> Paint {
    Paint::Linear((r.x, r.y), (r.x, r.bottom()), top, bottom)
}

/// Top to bottom through four (position, colour) stops.
pub fn vertical_stops(r: Rect, stops: [(f32, Color); 4]) -> Paint {
    Paint::Stops((r.x, r.y), (r.x, r.bottom()), stops)
}

pub fn horizontal(r: Rect, left: Color, right: Color) -> Paint {
    Paint::Linear((r.x, r.y), (r.right(), r.y), left, right)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Font {
    Regular,
    Semibold,
    /// Song titles and other large text.
    Display,
    /// Large, quiet numbers.
    Light,
    /// Technical digits for combo and score.
    Numbers,
    /// Bold and narrow, for the slanted cards.
    Condensed,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone)]
pub struct Image {
    bitmap: ID2D1Bitmap1,
    pub w: f32,
    pub h: f32,
}

struct Layout {
    layout: IDWriteTextLayout,
    width: f32,
    height: f32,
}

type LayoutKey = (String, Font, u32, u32, Align);

/// Positions and colours of up to four stops, rounded.
type GradientKey = [(u16, [u8; 4]); 4];

/// Moves the strongest opacity out of the stops, so that a gradient can fade without becoming
/// another gradient. `None` when there is nothing to see.
fn normalized<const N: usize>(
    stops: [(f32, Color); N],
) -> Option<(GradientKey, [D2D1_GRADIENT_STOP; N], f32)> {
    let opacity = stops.iter().map(|s| s.1.a).fold(0.0, f32::max);
    if opacity <= 0.0 {
        return None;
    }
    let stops = stops.map(|(position, c)| (position, Color { a: c.a / opacity, ..c }));
    let mut key = GradientKey::default();
    for (i, slot) in key.iter_mut().enumerate() {
        let (position, color) = stops[i.min(N - 1)];
        *slot = ((position * 65_535.0).round() as u16, color.key());
    }
    let stops = stops.map(|(position, c)| D2D1_GRADIENT_STOP { position, color: c.d2d() });
    Some((key, stops, opacity))
}

struct Swap {
    chain: IDXGISwapChain2,
    waitable: HANDLE,
    // Dropping these would remove the window's content.
    _composition: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
}

impl Drop for Swap {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.waitable);
        }
    }
}

/// Something to draw on: a window's swap chain, or a plain bitmap without one.
struct Surface {
    swap: Option<Swap>,
    target: Option<ID2D1Bitmap1>,
    size: (u32, u32),
    /// Size of the swap chain, which may be larger than the window.
    buffer: (u32, u32),
}

pub struct Gfx {
    dxgi: IDXGIDevice1,
    /// The main window first, then its panes.
    surfaces: Vec<Surface>,
    current: Cell<usize>,
    /// Whether the frames of the main window wait for the screen.
    pub synced: Cell<bool>,
    factory: ID2D1Factory1,
    ctx: ID2D1DeviceContext,
    write: IDWriteFactory,
    /// Text and display families.
    families: [PCWSTR; 2],
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    layouts: RefCell<HashMap<LayoutKey, Layout>>,
    /// Making a gradient is slow, and most are drawn again in the next frame, so they are kept.
    linear: RefCell<HashMap<GradientKey, ID2D1LinearGradientBrush>>,
    radial: RefCell<HashMap<GradientKey, ID2D1RadialGradientBrush>>,
    transform: Cell<Matrix3x2>,
    pub bitmap_limit: u32,
}

const FORMAT: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT {
    format: DXGI_FORMAT_B8G8R8A8_UNORM,
    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
};

fn bitmap_properties(options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: FORMAT,
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        colorContext: ManuallyDrop::new(None),
    }
}

impl Gfx {
    /// Frames are shown in `windows`, the main one first, which has the given size. Without a
    /// window they can be read back with [`Gfx::read`].
    pub fn new(windows: &[Option<HWND>], size: (u32, u32)) -> Result<Self> {
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                let result = D3D11CreateDevice(
                    None,
                    driver,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                );
                if result.is_ok() {
                    break;
                }
            }
            let device = device.ok_or_else(windows::core::Error::from_thread)?;
            let dxgi: IDXGIDevice1 = device.cast()?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let ctx = factory
                .CreateDevice(&dxgi)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            // ClearType needs an opaque background, which this window never has.
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let brush = ctx.CreateSolidColorBrush(&WHITE.d2d(), None)?;
            let round = factory.cast::<ID2D1Factory>()?.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            let bitmap_limit = ctx.GetMaximumBitmapSize();
            let mut gfx = Self {
                factory,
                ctx,
                families: families(&write),
                write,
                dxgi,
                surfaces: Vec::new(),
                current: Cell::new(0),
                synced: Cell::new(true),
                brush,
                round,
                layouts: Default::default(),
                linear: Default::default(),
                radial: Default::default(),
                transform: Cell::new(Matrix3x2::identity()),
                bitmap_limit,
            };
            for (i, window) in windows.iter().enumerate() {
                let size = if i == 0 { size } else { (64, 64) };
                let swap = window.map(|hwnd| create_swap(&gfx.dxgi, hwnd, size)).transpose()?;
                gfx.surfaces.push(Surface { swap, target: None, size, buffer: size });
                gfx.bind_target(i)?;
            }
            Ok(gfx)
        }
    }

    unsafe fn bind_target(&mut self, index: usize) -> Result<()> {
        unsafe {
            let surface = &self.surfaces[index];
            let target = match &surface.swap {
                Some(swap) => {
                    let surface: IDXGISurface = swap.chain.GetBuffer(0)?;
                    let options = D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
                    self.ctx
                        .CreateBitmapFromDxgiSurface(&surface, Some(&bitmap_properties(options)))?
                }
                None => {
                    let size = D2D_SIZE_U { width: surface.size.0, height: surface.size.1 };
                    let properties = bitmap_properties(D2D1_BITMAP_OPTIONS_TARGET);
                    self.ctx.CreateBitmap(size, None, 0, &properties)?
                }
            };
            self.surfaces[index].target = Some(target);
            Ok(())
        }
    }

    pub fn resize(&mut self, index: usize, size: (u32, u32)) -> Result<()> {
        let surface = &mut self.surfaces[index];
        if size == surface.size || size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        unsafe {
            surface.size = size;
            if surface.swap.is_some() {
                // New buffers are slow, and dragging an edge would ask for some on every frame.
                // The window shows only the part it covers, so larger ones do no harm.
                let (w, h) = surface.buffer;
                let fits = size.0 <= w && size.1 <= h;
                let wasteful = w * h > size.0 * size.1 * 6;
                if fits && !wasteful {
                    return Ok(());
                }
                let roomy = |new: u32, old: u32| {
                    let new = if wasteful { new } else { new.max(old) };
                    (new + new / 4).next_multiple_of(128)
                };
                surface.buffer = (roomy(size.0, w), roomy(size.1, h));
            }
            // The swap chain refuses to resize while anything still points at its buffers.
            self.ctx.SetTarget(None);
            surface.target = None;
            if let Some(swap) = &surface.swap {
                let flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
                swap.chain.ResizeBuffers(
                    0,
                    surface.buffer.0,
                    surface.buffer.1,
                    DXGI_FORMAT_UNKNOWN,
                    flags,
                )?;
            }
            self.bind_target(index)
        }
    }

    /// Signalled when the next frame can start; waiting on it keeps input latency low.
    pub fn frame_ready(&self) -> Option<HANDLE> {
        self.surfaces[0].swap.as_ref().map(|s| s.waitable)
    }

    pub fn begin(&self, index: usize) {
        self.current.set(index);
        // Titles scroll by the hundred, so the cache is emptied rather than left to grow.
        if self.layouts.borrow().len() > 600 {
            self.layouts.borrow_mut().clear();
        }
        if self.linear.borrow().len() > 600 {
            self.linear.borrow_mut().clear();
        }
        if self.radial.borrow().len() > 600 {
            self.radial.borrow_mut().clear();
        }
        unsafe {
            if let Some(target) = &self.surfaces[index].target {
                self.ctx.SetTarget(target);
            }
            self.ctx.BeginDraw();
            self.ctx.Clear(Some(&D2D1_COLOR_F::default()));
        }
        self.set_transform(Matrix3x2::identity());
    }

    /// Fails when the graphics device is lost; the caller then has to build a new `Gfx`.
    pub fn end(&self) -> Result<()> {
        unsafe {
            self.ctx.EndDraw(None, None)?;
            // Only the main window sets the pace.
            let index = self.current.get();
            match &self.surfaces[index].swap {
                Some(swap) => {
                    let wait = index == 0 && self.synced.get();
                    swap.chain.Present(u32::from(wait), DXGI_PRESENT(0)).ok()
                }
                None => Ok(()),
            }
        }
    }

    /// Copies the frame back as straight-alpha RGBA. Only for off-screen use.
    pub fn read(&self, index: usize) -> Result<Vec<u8>> {
        unsafe {
            let surface = &self.surfaces[index];
            let size = D2D_SIZE_U { width: surface.size.0, height: surface.size.1 };
            let options = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let copy = self.ctx.CreateBitmap(size, None, 0, &bitmap_properties(options))?;
            copy.CopyFromBitmap(None, surface.target.as_ref().expect("target is bound"), None)?;
            let map = copy.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut out = Vec::with_capacity((size.width * size.height * 4) as usize);
            for y in 0..size.height {
                let row = map.bits.add((y * map.pitch) as usize);
                for p in std::slice::from_raw_parts(row, size.width as usize * 4).as_chunks::<4>().0
                {
                    let a = u32::from(p[3]);
                    let un =
                        |c: u8| (u32::from(c) * 255).checked_div(a).unwrap_or(0).min(255) as u8;
                    out.extend([un(p[2]), un(p[1]), un(p[0]), p[3]]);
                }
            }
            copy.Unmap()?;
            Ok(out)
        }
    }

    pub fn transform(&self) -> Matrix3x2 {
        self.transform.get()
    }

    pub fn set_transform(&self, m: Matrix3x2) {
        self.transform.set(m);
        unsafe { self.ctx.SetTransform(&m) }
    }

    /// Runs `draw` with an extra transform applied inside the current one.
    pub fn with_transform(&self, m: Matrix3x2, draw: impl FnOnce()) {
        let old = self.transform();
        self.set_transform(m * old);
        draw();
        self.set_transform(old);
    }

    /// Everything inside `draw` adds light instead of covering what is behind it.
    pub fn additive(&self, draw: impl FnOnce()) {
        unsafe { self.ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_ADD) }
        draw();
        unsafe { self.ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER) }
    }

    pub fn clip(&self, area: Rect, draw: impl FnOnce()) {
        unsafe {
            self.ctx.PushAxisAlignedClip(&area.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        draw();
        unsafe { self.ctx.PopAxisAlignedClip() }
    }

    /// Like [`Gfx::clip`] with the top and bottom edges fading out over `fade` units.
    pub fn clip_faded(&self, area: Rect, fade: f32, draw: impl FnOnce()) {
        let edge = (fade / area.h).clamp(0.0, 0.5);
        self.masked(area, [(0.0, 0.0), (edge, 1.0), (1.0 - edge, 1.0), (1.0, 0.0)], draw);
    }

    /// Multiplies the opacity of `draw` by a vertical gradient of (position, opacity) stops.
    pub fn masked(&self, area: Rect, stops: [(f32, f32); 4], draw: impl FnOnce()) {
        self.mask(area, None, stops, draw);
    }

    /// Like [`Gfx::masked`], also cut to round corners. One step is half the work of two.
    pub fn masked_round(
        &self,
        area: Rect,
        radius: f32,
        stops: [(f32, f32); 4],
        draw: impl FnOnce(),
    ) {
        self.mask(area, self.rounded(area, radius).ok(), stops, draw);
    }

    fn mask(
        &self,
        area: Rect,
        shape: Option<ID2D1Geometry>,
        stops: [(f32, f32); 4],
        draw: impl FnOnce(),
    ) {
        let stops =
            stops.map(|(position, a)| D2D1_GRADIENT_STOP { position, color: WHITE.alpha(a).d2d() });
        unsafe {
            let brush = self.collection(&stops).and_then(|stops| {
                let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 { x: 0.0, y: area.y },
                    endPoint: Vector2 { x: 0.0, y: area.bottom() },
                };
                self.ctx.CreateLinearGradientBrush(&ends, None, &stops)?.cast::<ID2D1Brush>()
            });
            let mut parameters = layer(area, 1.0);
            parameters.opacityBrush = ManuallyDrop::new(brush.ok());
            parameters.geometricMask = ManuallyDrop::new(shape);
            self.ctx.PushLayer(&parameters, None);
            ManuallyDrop::drop(&mut parameters.opacityBrush);
            ManuallyDrop::drop(&mut parameters.geometricMask);
        }
        draw();
        unsafe { self.ctx.PopLayer() }
    }

    fn clip_to(&self, bounds: Rect, shape: Result<ID2D1Geometry>, draw: impl FnOnce()) {
        let Ok(shape) = shape else { return draw() };
        let mut parameters = layer(bounds, 1.0);
        parameters.geometricMask = ManuallyDrop::new(Some(shape));
        unsafe {
            self.ctx.PushLayer(&parameters, None);
            ManuallyDrop::drop(&mut parameters.geometricMask);
        }
        draw();
        unsafe { self.ctx.PopLayer() }
    }

    pub fn clip_round(&self, area: Rect, radius: f32, draw: impl FnOnce()) {
        self.clip_to(area, self.rounded(area, radius), draw);
    }

    fn rounded(&self, area: Rect, radius: f32) -> Result<ID2D1Geometry> {
        let shape = D2D1_ROUNDED_RECT { rect: area.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.factory.CreateRoundedRectangleGeometry(&shape)?.cast() }
    }

    pub fn clip_polygon(&self, points: &[(f32, f32)], draw: impl FnOnce()) {
        let min = points.iter().fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
        let max = points.iter().fold((f32::MIN, f32::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
        let bounds = rect(min.0, min.1, max.0 - min.0, max.1 - min.1);
        self.clip_to(bounds, self.geometry(points, true), draw);
    }

    /// Fades everything inside `draw` as one image.
    pub fn faded(&self, area: Rect, opacity: f32, draw: impl FnOnce()) {
        if opacity >= 0.999 {
            return draw();
        }
        if opacity <= 0.001 {
            return;
        }
        unsafe { self.ctx.PushLayer(&layer(area, opacity), None) }
        draw();
        unsafe { self.ctx.PopLayer() }
    }

    fn rt(&self) -> &ID2D1RenderTarget {
        &self.ctx
    }

    fn paint(&self, paint: Paint, draw: impl FnOnce(&ID2D1Brush)) {
        let point = |(x, y)| Vector2 { x, y };
        unsafe {
            match paint {
                Paint::Solid(c) => {
                    self.brush.SetColor(&c.d2d());
                    draw(&self.brush);
                }
                Paint::Linear(from, to, a, b) => {
                    self.draw_linear(point(from), point(to), [(0.0, a), (1.0, b)], draw);
                }
                Paint::Stops(from, to, stops) => {
                    self.draw_linear(point(from), point(to), stops, draw);
                }
                Paint::Radial(center, radius, a, b) => {
                    let Some((key, stops, opacity)) = normalized([(0.0, a), (1.0, b)]) else {
                        return;
                    };
                    let mut cache = self.radial.borrow_mut();
                    let brush = match cache.entry(key) {
                        Entry::Occupied(brush) => brush.into_mut(),
                        Entry::Vacant(place) => {
                            let shape = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES::default();
                            let brush = self.collection(&stops).and_then(|stops| {
                                self.ctx.CreateRadialGradientBrush(&shape, None, &stops)
                            });
                            let Ok(brush) = brush else { return };
                            place.insert(brush)
                        }
                    };
                    brush.SetCenter(point(center));
                    brush.SetRadiusX(radius);
                    brush.SetRadiusY(radius);
                    brush.SetOpacity(opacity);
                    draw(brush);
                }
            }
        }
    }

    unsafe fn draw_linear<const N: usize>(
        &self,
        from: Vector2,
        to: Vector2,
        stops: [(f32, Color); N],
        draw: impl FnOnce(&ID2D1Brush),
    ) {
        let Some((key, stops, opacity)) = normalized(stops) else { return };
        let mut cache = self.linear.borrow_mut();
        unsafe {
            let brush = match cache.entry(key) {
                Entry::Occupied(brush) => brush.into_mut(),
                Entry::Vacant(place) => {
                    let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
                    let brush = self
                        .collection(&stops)
                        .and_then(|stops| self.ctx.CreateLinearGradientBrush(&ends, None, &stops));
                    let Ok(brush) = brush else { return };
                    place.insert(brush)
                }
            };
            brush.SetStartPoint(from);
            brush.SetEndPoint(to);
            brush.SetOpacity(opacity);
            draw(brush);
        }
    }

    fn collection(&self, stops: &[D2D1_GRADIENT_STOP]) -> Result<ID2D1GradientStopCollection> {
        unsafe {
            self.rt().CreateGradientStopCollection(stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        }
    }

    pub fn fill(&self, r: Rect, paint: impl Into<Paint>) {
        self.paint(paint.into(), |b| unsafe { self.ctx.FillRectangle(&r.d2d(), b) });
    }

    pub fn fill_round(&self, r: Rect, radius: f32, paint: impl Into<Paint>) {
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        self.paint(paint.into(), |b| unsafe { self.ctx.FillRoundedRectangle(&shape, b) });
    }

    pub fn stroke_round(&self, r: Rect, radius: f32, width: f32, paint: impl Into<Paint>) {
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        self.paint(paint.into(), |b| unsafe {
            self.ctx.DrawRoundedRectangle(&shape, b, width, None);
        });
    }

    pub fn circle(&self, (x, y): (f32, f32), radius: f32, paint: impl Into<Paint>) {
        let shape = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: radius, radiusY: radius };
        self.paint(paint.into(), |b| unsafe { self.ctx.FillEllipse(&shape, b) });
    }

    pub fn ring(&self, (x, y): (f32, f32), radius: f32, width: f32, paint: impl Into<Paint>) {
        let shape = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: radius, radiusY: radius };
        self.paint(paint.into(), |b| unsafe { self.ctx.DrawEllipse(&shape, b, width, None) });
    }

    pub fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, paint: impl Into<Paint>) {
        let (a, b) = (Vector2 { x: a.0, y: a.1 }, Vector2 { x: b.0, y: b.1 });
        self.paint(paint.into(), |brush| unsafe {
            self.ctx.DrawLine(a, b, brush, width, &self.round);
        });
    }

    fn geometry(&self, points: &[(f32, f32)], closed: bool) -> Result<ID2D1Geometry> {
        let points: Vec<_> = points.iter().map(|&(x, y)| Vector2 { x, y }).collect();
        unsafe {
            let geometry = self.factory.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&points[1..]);
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close()?;
            geometry.cast()
        }
    }

    pub fn polygon(&self, points: &[(f32, f32)], paint: impl Into<Paint>) {
        if let Ok(shape) = self.geometry(points, true) {
            self.paint(paint.into(), |b| unsafe { self.ctx.FillGeometry(&shape, b, None) });
        }
    }

    /// Corners and ends are rounded.
    pub fn outline(
        &self,
        points: &[(f32, f32)],
        closed: bool,
        width: f32,
        paint: impl Into<Paint>,
    ) {
        if let Ok(shape) = self.geometry(points, closed) {
            self.paint(paint.into(), |b| unsafe {
                self.ctx.DrawGeometry(&shape, b, width, &self.round);
            });
        }
    }

    /// `rgba` holds straight-alpha pixels, as image files store them.
    pub fn image(&self, w: u32, h: u32, rgba: &[u8]) -> Result<Image> {
        assert_eq!(rgba.len(), w as usize * h as usize * 4);
        let mut bgra = Vec::with_capacity(rgba.len());
        for p in rgba.as_chunks::<4>().0 {
            let a = u32::from(p[3]);
            let pre = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
            bgra.extend([pre(p[2]), pre(p[1]), pre(p[0]), p[3]]);
        }
        let bitmap = unsafe {
            self.ctx.CreateBitmap(
                D2D_SIZE_U { width: w, height: h },
                Some(bgra.as_ptr().cast()),
                w * 4,
                &bitmap_properties(D2D1_BITMAP_OPTIONS_NONE),
            )?
        };
        Ok(Image { bitmap, w: w as f32, h: h as f32 })
    }

    pub fn draw_image(&self, image: &Image, to: Rect, opacity: f32) {
        self.draw_image_part(image, rect(0.0, 0.0, image.w, image.h), to, opacity);
    }

    /// Fills `to` without distorting the image; `focus` (0 top, 1 bottom) picks what is kept.
    pub fn draw_cover(&self, image: &Image, to: Rect, focus: f32, opacity: f32) {
        let scale = (to.w / image.w).max(to.h / image.h);
        let (w, h) = (to.w / scale, to.h / scale);
        let from = rect((image.w - w) / 2.0, (image.h - h) * focus, w, h);
        self.draw_image_part(image, from, to, opacity);
    }

    /// Light around a point. `flat` squeezes it vertically.
    pub fn glow(&self, (x, y): (f32, f32), radius: f32, flat: f32, color: Color) {
        let center = Vector2 { x, y };
        self.with_transform(Matrix3x2::scale_around(1.0, flat, center), || {
            self.circle(
                (x, y),
                radius,
                Paint::Radial((x, y), radius, color.alpha(0.42), color.alpha(0.0)),
            );
            let core = radius * 0.5;
            let bright = color.mix(WHITE.alpha(color.a), 0.55);
            self.circle(
                (x, y),
                core,
                Paint::Radial((x, y), core, bright.alpha(0.75), color.alpha(0.0)),
            );
        });
    }

    /// A dark area without an edge: full strength inside `core`, gone `spread` units outside it.
    pub fn shade(&self, core: Rect, radius: f32, spread: f32, color: Color) {
        const STEPS: usize = 44;
        let mut reached = 0.0;
        for i in 1..=STEPS {
            let t = i as f32 / STEPS as f32;
            let target = color.a * t * t * (3.0 - 2.0 * t);
            let grow = spread * (1.0 - t);
            let step = (target - reached) / (1.0 - reached);
            self.fill_round(core.inset(-grow), radius + grow, color.alpha(step));
            reached = target;
        }
    }

    /// A soft halo around a rounded shape, `spread` units wide.
    pub fn halo(&self, r: Rect, radius: f32, spread: f32, color: Color) {
        const STEPS: usize = 6;
        for i in 1..=STEPS {
            let grow = spread * i as f32 / STEPS as f32;
            let weight = (1.0 - (i - 1) as f32 / STEPS as f32).powi(2);
            self.fill_round(r.inset(-grow), radius + grow, color.alpha(0.16 * weight));
        }
    }

    pub fn draw_image_part(&self, image: &Image, from: Rect, to: Rect, opacity: f32) {
        unsafe {
            self.ctx.DrawBitmap(
                &image.bitmap,
                Some(&to.d2d()),
                opacity.clamp(0.0, 1.0),
                // Skins ship images several times larger than they appear here.
                D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                Some(&from.d2d()),
                None,
            );
        }
    }

    /// Paints with the image's shape but a single colour (for tinted sprites).
    pub fn draw_image_tinted(&self, image: &Image, to: Rect, color: Color) {
        unsafe {
            let properties = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
            };
            let Ok(mask) = self.ctx.CreateBitmapBrush(&image.bitmap, Some(&properties), None)
            else {
                return;
            };
            mask.SetTransform(&Matrix3x2 {
                m11: to.w / image.w,
                m12: 0.0,
                m21: 0.0,
                m22: to.h / image.h,
                m31: to.x,
                m32: to.y,
            });
            let mut parameters = layer(to, 1.0);
            parameters.opacityBrush = ManuallyDrop::new(mask.cast().ok());
            self.ctx.PushLayer(&parameters, None);
            ManuallyDrop::drop(&mut parameters.opacityBrush);
            self.fill(to, color);
            self.ctx.PopLayer();
        }
    }

    fn with_layout<T>(
        &self,
        text: &str,
        font: Font,
        size: f32,
        width: f32,
        align: Align,
        use_it: impl FnOnce(&Layout) -> T,
    ) -> Option<T> {
        let key = (text.to_string(), font, size.to_bits(), width.to_bits(), align);
        if let Some(layout) = self.layouts.borrow().get(&key) {
            return Some(use_it(layout));
        }
        let layout = unsafe { self.create_layout(text, font, size, width, align) }.ok()?;
        let result = use_it(&layout);
        self.layouts.borrow_mut().insert(key, layout);
        Some(result)
    }

    unsafe fn create_layout(
        &self,
        text: &str,
        font: Font,
        size: f32,
        width: f32,
        align: Align,
    ) -> Result<Layout> {
        let (family, weight) = match font {
            Font::Regular => (self.families[0], DWRITE_FONT_WEIGHT_NORMAL),
            Font::Semibold => (self.families[0], DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::Display => (self.families[1], DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::Light => (self.families[1], DWRITE_FONT_WEIGHT_LIGHT),
            Font::Numbers => (w!("Bahnschrift"), DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::Condensed => (w!("Bahnschrift"), DWRITE_FONT_WEIGHT_BOLD),
        };
        let stretch = match font {
            Font::Condensed => DWRITE_FONT_STRETCH_SEMI_CONDENSED,
            _ => DWRITE_FONT_STRETCH_NORMAL,
        };
        unsafe {
            let format = self.write.CreateTextFormat(
                family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                stretch,
                size,
                w!("en-us"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            // Long song titles end in an ellipsis instead of running over their neighbours.
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            let sign = self.write.CreateEllipsisTrimmingSign(&format)?;
            format.SetTrimming(&trimming, &sign)?;
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let layout = self.write.CreateTextLayout(&utf16, &format, width, size * 2.0)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            Ok(Layout { layout, width: metrics.width, height: metrics.height })
        }
    }

    /// Draws one line of text, vertically centred in `area`.
    pub fn text(
        &self,
        text: &str,
        font: Font,
        size: f32,
        area: Rect,
        align: Align,
        paint: impl Into<Paint>,
    ) {
        self.with_layout(text, font, size, area.w.max(0.0), align, |l| {
            let origin = Vector2 { x: area.x, y: area.y + (area.h - l.height) / 2.0 };
            self.paint(paint.into(), |b| unsafe {
                // Colour fonts keep emoji in song titles recognisable.
                let options = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
                self.rt().DrawTextLayout(origin, &l.layout, b, options);
            });
        });
    }

    /// Text with a soft dark edge, readable over whatever the desktop shows behind it.
    #[allow(clippy::too_many_arguments)]
    pub fn text_shadowed(
        &self,
        text: &str,
        font: Font,
        size: f32,
        area: Rect,
        align: Align,
        paint: impl Into<Paint>,
        opacity: f32,
    ) {
        let offset = (size * 0.045).max(0.8);
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.4)] {
            let moved = rect(area.x + dx * offset, area.y + dy * offset, area.w, area.h);
            self.text(text, font, size, moved, align, BLACK.alpha(0.3 * opacity));
        }
        self.text(text, font, size, area, align, paint);
    }

    pub fn text_width(&self, text: &str, font: Font, size: f32) -> f32 {
        self.with_layout(text, font, size, 10_000.0, Align::Left, |l| l.width).unwrap_or(0.0)
    }
}

/// Windows 11 has a sharper version of its interface font; Windows 10 does not.
fn families(write: &IDWriteFactory) -> [PCWSTR; 2] {
    let variable = [w!("Segoe UI Variable Text"), w!("Segoe UI Variable Display")];
    let (mut index, mut exists) = (0, BOOL(0));
    let mut fonts = None;
    unsafe {
        let _ = write.GetSystemFontCollection(&mut fonts, false);
        if let Some(fonts) = fonts {
            let _ = fonts.FindFamilyName(variable[1], &mut index, &mut exists);
        }
    }
    if exists.as_bool() { variable } else { [w!("Segoe UI"); 2] }
}

fn layer(area: Rect, opacity: f32) -> D2D1_LAYER_PARAMETERS1 {
    D2D1_LAYER_PARAMETERS1 {
        contentBounds: area.d2d(),
        geometricMask: ManuallyDrop::new(None),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity,
        opacityBrush: ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    }
}

unsafe fn create_swap(dxgi: &IDXGIDevice1, window: HWND, size: (u32, u32)) -> Result<Swap> {
    unsafe {
        let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
        let description = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0.max(1),
            Height: size.1.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            // One on the screen, one waiting and one to draw on, for more frames than it shows.
            BufferCount: 3,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            ..Default::default()
        };
        let chain: IDXGISwapChain2 =
            factory.CreateSwapChainForComposition(dxgi, &description, None)?.cast()?;
        chain.SetMaximumFrameLatency(1)?;
        let composition: IDCompositionDevice = DCompositionCreateDevice(dxgi)?;
        let target = composition.CreateTargetForHwnd(window, true)?;
        let visual = composition.CreateVisual()?;
        visual.SetContent(&chain)?;
        target.SetRoot(&visual)?;
        composition.Commit()?;
        Ok(Swap {
            waitable: chain.GetFrameLatencyWaitableObject(),
            chain,
            _composition: composition,
            _target: target,
            _visual: visual,
        })
    }
}
