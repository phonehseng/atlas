//! drawing on a window with direct2d: flat boxes, lines, pictures and text, in units that follow the screen's scaling
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::thread::JoinHandle;
use windows::Win32::Foundation::{DXGI_STATUS_OCCLUDED, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{BOOL, HSTRING, Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn holds(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    /// this far of the way from here to another rectangle
    pub fn toward(&self, to: Rect, share: f32) -> Rect {
        let mix = |a: f32, b: f32| a + (b - a) * share;
        Rect::new(
            mix(self.x, to.x),
            mix(self.y, to.y),
            mix(self.w, to.w),
            mix(self.h, to.h),
        )
    }
    fn raw(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.right(),
            bottom: self.bottom(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Font {
    pub size: u16,
    pub bold: bool,
    /// one line cut off with dots, or as many lines as fit
    pub wrap: bool,
    /// a sign from windows' icon font instead of words
    pub icon: bool,
}

pub const fn font(size: u16) -> Font {
    Font {
        size,
        bold: false,
        wrap: false,
        icon: false,
    }
}

pub const fn icon(size: u16) -> Font {
    Font {
        size,
        bold: false,
        wrap: false,
        icon: true,
    }
}

impl Font {
    pub const fn bold(self) -> Self {
        Self { bold: true, ..self }
    }
    pub const fn wrap(self) -> Self {
        Self { wrap: true, ..self }
    }
}

#[derive(Clone)]
pub struct Factories {
    d2d: ID2D1Factory1,
    write: IDWriteFactory,
    smooth: IDWriteRenderingParams,
    /// the newest of windows' own fonts this pc has: for small text, for headings, for icons
    names: [&'static str; 3],
    /// one for everything atlas draws
    device: Rc<RefCell<Device>>,
}

enum Device {
    Coming(JoinHandle<Result<ID3D11Device>>),
    Here(ID3D11Device),
    None,
}

/// waking the graphics driver takes longer than everything else before the first picture together, so it is asked for
/// first and beside the rest
pub struct HeadStart(JoinHandle<Result<ID3D11Device>>);

pub fn head_start() -> HeadStart {
    HeadStart(std::thread::spawn(any_device))
}

impl Factories {
    pub fn new(start: HeadStart) -> Result<Self> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let usual = write.CreateRenderingParams()?;
            // letters keep their true shape in both directions instead of being bent to the pixel grid
            let smooth = write.CreateCustomRenderingParams(
                usual.GetGamma(),
                usual.GetEnhancedContrast(),
                0.0,
                DWRITE_PIXEL_GEOMETRY_FLAT,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
            )?;
            let mut fonts = None;
            write.GetSystemFontCollection(&mut fonts, false)?;
            let newest = |names: &[&'static str]| {
                let has = |name: &&&'static str| {
                    let (mut place, mut found) = (0, BOOL(0));
                    let looked = fonts
                        .as_ref()
                        .map(|f| f.FindFamilyName(&HSTRING::from(**name), &mut place, &mut found));
                    looked.is_some_and(|result| result.is_ok()) && found.as_bool()
                };
                names.iter().find(has).copied().unwrap_or(names[names.len() - 1])
            };
            let names = [
                newest(&["Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI"]),
                newest(&["Segoe UI Variable Display", "Segoe UI Variable", "Segoe UI"]),
                newest(&["Segoe Fluent Icons", "Segoe MDL2 Assets"]),
            ];
            Ok(Self {
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                write,
                smooth,
                names,
                device: Rc::new(RefCell::new(Device::Coming(start.0))),
            })
        }
    }

    fn device(&self) -> Result<ID3D11Device> {
        let mut kept = self.device.borrow_mut();
        let device = match std::mem::replace(&mut *kept, Device::None) {
            Device::Coming(thread) => thread.join().unwrap_or_else(|_| any_device())?,
            // a new driver or a graphics card that was unplugged ends the old one
            Device::Here(device) if unsafe { device.GetDeviceRemovedReason() }.is_ok() => device,
            _ => any_device()?,
        };
        *kept = Device::Here(device.clone());
        Ok(device)
    }
}

/// what one window draws with. the frames go through a swap chain because the simpler window target throws frames
/// away while another window covers this one, and then shows an old page when it comes back
struct Target {
    context: ID2D1DeviceContext,
    chain: IDXGISwapChain1,
    brush: ID2D1SolidColorBrush,
}

impl Target {
    fn new(factories: &Factories, window: HWND, size: (u32, u32)) -> Result<Self> {
        unsafe {
            let device = factories.device()?;
            let dxgi: IDXGIDevice1 = device.cast()?;
            dxgi.SetMaximumFrameLatency(1)?;
            let look = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let chain = factory.CreateSwapChainForHwnd(&device, window, &look, None, None)?;
            factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)?;
            let context = factories
                .d2d
                .CreateDevice(&dxgi)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            context.SetTextRenderingParams(&factories.smooth);
            let brush = context.CreateSolidColorBrush(&color(0), None)?;
            let target = Self { context, chain, brush };
            target.attach()?;
            Ok(target)
        }
    }

    /// points the drawing at the chain's picture
    fn attach(&self) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = self.chain.GetBuffer(0)?;
            let look = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let picture = self.context.CreateBitmapFromDxgiSurface(&surface, Some(&look))?;
            self.context.SetTarget(&picture);
        }
        Ok(())
    }

    /// width, height, then the pixels
    #[cfg(debug_assertions)]
    fn save(&self, file: &std::path::Path) -> Result<()> {
        use windows::Win32::Graphics::Direct3D11::*;
        unsafe {
            let picture: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            let mut look = D3D11_TEXTURE2D_DESC::default();
            picture.GetDesc(&mut look);
            (look.Usage, look.BindFlags, look.MiscFlags) = (D3D11_USAGE_STAGING, 0, 0);
            look.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let device = picture.GetDevice()?;
            let context = device.GetImmediateContext()?;
            let mut copy = None;
            device.CreateTexture2D(&look, None, Some(&mut copy))?;
            let copy = copy.ok_or_else(windows::core::Error::from_thread)?;
            context.CopyResource(&copy, &picture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let mut bytes = [look.Width.to_le_bytes(), look.Height.to_le_bytes()].concat();
            for row in 0..look.Height as usize {
                let start = (map.pData as *const u8).add(row * map.RowPitch as usize);
                bytes.extend_from_slice(std::slice::from_raw_parts(start, look.Width as usize * 4));
            }
            context.Unmap(&copy, 0);
            // written beside it and renamed, so a reader never sees half a picture
            let part = file.with_extension("part");
            let _ = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, file));
        }
        Ok(())
    }

    fn resize(&self, size: (u32, u32)) -> Result<()> {
        unsafe {
            self.context.SetTarget(None); // the chain only resizes when nobody holds its pictures
            self.chain
                .ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.attach()
    }
}

/// a pc without a working graphics driver draws with the processor instead
fn any_device() -> Result<ID3D11Device> {
    device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| device(D3D_DRIVER_TYPE_WARP))
}

fn device(kind: windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;
    // flat boxes and pictures don't need the driver's own row of threads
    let how = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            how,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?
    };
    device.ok_or_else(windows::core::Error::from_thread)
}

pub struct Canvas {
    pub window: HWND,
    factories: Factories,
    target: Option<Target>,
    formats: HashMap<Font, IDWriteTextFormat>,
    size: (u32, u32),
    pub scale: f32,
    /// tests look at the finished frame through this file, because windows only shows frames while a screen is on
    #[cfg(debug_assertions)]
    pub save_to: Option<std::path::PathBuf>,
}

impl Canvas {
    pub fn new(window: HWND, factories: &Factories) -> Self {
        Self {
            window,
            factories: factories.clone(),
            target: None,
            formats: HashMap::new(),
            size: (0, 0),
            scale: scale(window),
            #[cfg(debug_assertions)]
            save_to: None,
        }
    }

    /// the window's size in drawing units
    pub fn area(&self) -> (f32, f32) {
        let mut rect = RECT::default();
        let _ = unsafe { GetClientRect(self.window, &mut rect) };
        (rect.right as f32 / self.scale, rect.bottom as f32 / self.scale)
    }

    /// true when everything drawn before, pictures included, belongs to a lost screen and has to be made again
    pub fn begin(&mut self) -> Result<bool> {
        let mut rect = RECT::default();
        unsafe { GetClientRect(self.window, &mut rect)? };
        self.scale = scale(self.window);
        let size = (rect.right.max(1) as u32, rect.bottom.max(1) as u32);
        let fresh = self.target.is_none();
        if fresh {
            self.target = Some(Target::new(&self.factories, self.window, size)?);
        } else if size != self.size
            && let Err(error) = self.parts().resize(size)
        {
            self.target = None; // start over with the next frame
            return Err(error);
        }
        self.size = size;
        let context = &self.parts().context;
        unsafe {
            context.SetDpi(96.0 * self.scale, 96.0 * self.scale);
            context.BeginDraw();
        }
        Ok(fresh)
    }

    /// false when windows threw the frame away because something covers the window
    pub fn end(&mut self) -> bool {
        #[cfg(debug_assertions)]
        let save_to = self.save_to.take();
        let target = self.parts();
        let mut covered = false;
        let shown = unsafe { target.context.EndDraw(None, None) }.and_then(|()| {
            #[cfg(debug_assertions)]
            if let Some(file) = save_to {
                target.save(&file)?;
            }
            let result = unsafe { target.chain.Present(0, DXGI_PRESENT(0)) };
            covered = result == DXGI_STATUS_OCCLUDED;
            result.ok()
        });
        if let Err(error) = shown {
            crate::log::write(&format!("a frame was lost: {error}"));
            self.target = None; // usually the graphics driver restarted; the next frame starts clean
        }
        !covered
    }

    /// would a frame drawn now be seen?
    pub fn visible(&self) -> bool {
        self.target
            .as_ref()
            .is_none_or(|t| unsafe { t.chain.Present(0, DXGI_PRESENT_TEST) } != DXGI_STATUS_OCCLUDED)
    }

    fn parts(&self) -> &Target {
        self.target.as_ref().expect("drawing happens between begin and end")
    }

    fn ink(&self, rgb: u32) -> &ID2D1SolidColorBrush {
        let brush = &self.parts().brush;
        unsafe {
            brush.SetColor(&color(rgb));
            brush.SetOpacity(1.0);
        }
        brush
    }

    /// a see-through rounded shape, for soft shadows
    pub fn shade(&self, rect: Rect, radius: f32, opacity: f32) {
        let brush = self.ink(0);
        unsafe {
            brush.SetOpacity(opacity);
            let shape = D2D1_ROUNDED_RECT {
                rect: rect.raw(),
                radiusX: radius,
                radiusY: radius,
            };
            self.parts().context.FillRoundedRectangle(&shape, brush);
        }
    }

    /// a see-through layer over what's drawn already
    pub fn veil(&self, rect: Rect, rgb: u32, opacity: f32) {
        let brush = self.ink(rgb);
        unsafe {
            brush.SetOpacity(opacity);
            self.parts().context.FillRectangle(&rect.raw(), brush);
        }
    }

    pub fn clear(&self, rgb: u32) {
        unsafe { self.parts().context.Clear(Some(&color(rgb))) };
    }

    pub fn fill(&self, rect: Rect, rgb: u32) {
        unsafe { self.parts().context.FillRectangle(&rect.raw(), self.ink(rgb)) };
    }

    pub fn round(&self, rect: Rect, radius: f32, rgb: u32) {
        let shape = D2D1_ROUNDED_RECT {
            rect: rect.raw(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe { self.parts().context.FillRoundedRectangle(&shape, self.ink(rgb)) };
    }

    /// nothing is drawn outside the rectangle until stop_clip
    pub fn start_clip(&self, rect: Rect) {
        unsafe {
            self.parts()
                .context
                .PushAxisAlignedClip(&rect.raw(), D2D1_ANTIALIAS_MODE_ALIASED)
        };
    }

    pub fn stop_clip(&self) {
        unsafe { self.parts().context.PopAxisAlignedClip() };
    }

    fn format(&mut self, font: Font) -> Result<IDWriteTextFormat> {
        if let Some(format) = self.formats.get(&font) {
            return Ok(format.clone());
        }
        let weight = if font.bold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let write = &self.factories.write;
        let [small, heading, icons] = self.factories.names;
        let name = HSTRING::from(if font.icon {
            icons
        } else if font.size >= 20 {
            heading
        } else {
            small
        });
        let format = unsafe {
            let format = write.CreateTextFormat(
                &name,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font.size as f32,
                w!("en-us"),
            )?;
            format.SetWordWrapping(if font.wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            format.SetTrimming(&trimming, &write.CreateEllipsisTrimmingSign(&format)?)?;
            format
        };
        self.formats.insert(font, format.clone());
        Ok(format)
    }

    fn layout(&mut self, text: &str, font: Font, width: f32, height: f32) -> Result<IDWriteTextLayout> {
        let format = self.format(font)?;
        let text = HSTRING::from(text);
        unsafe {
            self.factories
                .write
                .CreateTextLayout(&text, &format, width.max(0.0), height.max(0.0))
        }
    }

    pub fn text(&mut self, text: &str, rect: Rect, font: Font, rgb: u32) {
        if let Ok(layout) = self.layout(text, font, rect.w, rect.h) {
            let at = Vector2 { X: rect.x, Y: rect.y };
            unsafe {
                self.parts()
                    .context
                    .DrawTextLayout(at, &layout, self.ink(rgb), D2D1_DRAW_TEXT_OPTIONS_CLIP)
            };
        }
    }

    /// width and height the text takes when it may be this wide
    pub fn measure(&mut self, text: &str, font: Font, width: f32) -> (f32, f32) {
        let mut size = DWRITE_TEXT_METRICS::default();
        if let Ok(layout) = self.layout(text, font, width, 10_000.0) {
            let _ = unsafe { layout.GetMetrics(&mut size) };
        }
        (size.widthIncludingTrailingWhitespace.ceil(), size.height.ceil())
    }

    pub fn picture(&self, pixels: &[u8], width: u32, height: u32) -> Result<ID2D1Bitmap> {
        let look = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U { width, height };
        let target: &ID2D1RenderTarget = &self.parts().context;
        unsafe { target.CreateBitmap(size, Some(pixels.as_ptr() as *const _), width * 4, &look) }
    }

    /// fills the rectangle with the picture, cutting off what doesn't fit
    pub fn draw_picture(&self, picture: &ID2D1Bitmap, rect: Rect, radius: f32, opacity: f32) {
        let draw = || -> Result<()> {
            unsafe {
                let size = picture.GetSize();
                let zoom = (rect.w / size.width).max(rect.h / size.height);
                // posters are cut near the top, where the faces are
                let place = Matrix3x2 {
                    M11: zoom,
                    M22: zoom,
                    M31: rect.x - (size.width * zoom - rect.w) / 2.0,
                    M32: rect.y - (size.height * zoom - rect.h) * 0.25,
                    ..Default::default()
                };
                let context = &self.parts().context;
                let look = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                };
                let how = D2D1_BRUSH_PROPERTIES {
                    opacity,
                    transform: place,
                };
                let brush = context.CreateBitmapBrush(picture, Some(&look), Some(&how))?;
                let shape = D2D1_ROUNDED_RECT {
                    rect: rect.raw(),
                    radiusX: radius,
                    radiusY: radius,
                };
                context.FillRoundedRectangle(&shape, &brush);
            }
            Ok(())
        };
        let _ = draw();
    }
}

fn scale(window: HWND) -> f32 {
    unsafe { GetDpiForWindow(window) }.max(96) as f32 / 96.0
}

fn color(rgb: u32) -> D2D1_COLOR_F {
    let part = |shift: u32| (rgb >> shift & 0xff) as f32 / 255.0;
    D2D1_COLOR_F {
        r: part(16),
        g: part(8),
        b: part(0),
        a: 1.0,
    }
}
