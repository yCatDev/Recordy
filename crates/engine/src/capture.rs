//! Pictures of one monitor, through Windows.Graphics.Capture.

use crate::error::{Result, fail};
use crate::gpu::Gpu;
use std::time::{Duration, Instant};
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::Interface;

/// A part of the desktop, in real pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    /// The area cut to the monitor it is on, in the monitor's own pixels, with the even sides
    /// that H.264 needs.
    fn on_monitor(self) -> Result<(HMONITOR, Area)> {
        let middle = POINT { x: self.x + self.width as i32 / 2, y: self.y + self.height as i32 / 2 };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: `info` has its size set.
        let monitor = unsafe {
            let monitor = MonitorFromPoint(middle, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &mut info).ok()?;
            monitor
        };
        Ok((monitor, self.within(info.rcMonitor.left, info.rcMonitor.top, info.rcMonitor.right, info.rcMonitor.bottom)?))
    }

    fn within(self, left: i32, top: i32, right: i32, bottom: i32) -> Result<Area> {
        let (x0, y0) = (self.x.clamp(left, right), self.y.clamp(top, bottom));
        let x1 = (self.x + self.width as i32).clamp(left, right);
        let y1 = (self.y + self.height as i32).clamp(top, bottom);
        let area = Area { x: x0 - left, y: y0 - top, width: (x1 - x0) as u32 & !1, height: (y1 - y0) as u32 & !1 };
        if area.width < 160 || area.height < 64 {
            return fail("The area is too small to record.");
        }
        if area.width > 4096 || area.height > 4096 {
            return fail("The area is too large: H.264 stops at 4096 pixels a side.");
        }
        Ok(area)
    }
}

pub struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// The newest picture of the area.
    pub latest: ID3D11Texture2D,
    pub area: Area,
}

impl Capture {
    /// Starts to capture, with or without the mouse cursor, and waits for the first picture.
    pub fn start(gpu: &Gpu, area: Area, cursor: bool) -> Result<Self> {
        let (monitor, area) = area.on_monitor()?;
        // SAFETY: plain COM and WinRT calls with live objects.
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(monitor)?;
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&gpu.device.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                3,
                item.Size()?,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            // Older Windows 10 has no way to turn the yellow border off, and a slower limit.
            session.SetIsBorderRequired(false).ok();
            session.SetMinUpdateInterval(TimeSpan { duration: 10_000 }).ok();
            session.SetIsCursorCaptureEnabled(cursor).ok();
            let mut latest = None;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: area.width,
                Height: area.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                ..Default::default()
            };
            gpu.device.CreateTexture2D(&desc, None, Some(&mut latest))?;
            let Some(latest) = latest else { return fail("No memory for the picture.") };
            session.StartCapture()?;
            let capture = Self { pool, session, latest, area };
            let since = Instant::now();
            while !capture.update(gpu)? {
                if since.elapsed() > Duration::from_secs(3) {
                    return fail("Windows gave no picture of the screen.");
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(capture)
        }
    }

    /// Shows or hides the mouse cursor in the pictures from now on.
    pub fn set_cursor(&self, on: bool) {
        // Windows 10 1903 and 1909 cannot hide it.
        self.session.SetIsCursorCaptureEnabled(on).ok();
    }

    /// Copies the newest picture into `latest`. `false` when nothing changed on the screen.
    pub fn update(&self, gpu: &Gpu) -> Result<bool> {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let Some(frame) = newest else { return Ok(false) };
        let Area { x, y, width, height } = self.area;
        let area = D3D11_BOX { left: x as u32, top: y as u32, front: 0, right: x as u32 + width, bottom: y as u32 + height, back: 1 };
        // SAFETY: the box lies inside the monitor's picture, and the frame is alive until the
        // copy is queued.
        unsafe {
            let from: ID3D11Texture2D = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            gpu.context.CopySubresourceRegion(&self.latest, 0, 0, 0, 0, &from, 0, Some(&area));
        }
        frame.Close().ok();
        Ok(true)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.session.Close().ok();
        self.pool.Close().ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_is_cut_to_its_monitor_and_made_even() {
        let area = Area { x: -10, y: 5, width: 401, height: 303 };
        assert_eq!(area.within(0, 0, 3440, 1440).unwrap(), Area { x: 0, y: 5, width: 390, height: 302 });
        let second = Area { x: -1900, y: 100, width: 400, height: 300 };
        assert_eq!(second.within(-1920, 0, 0, 1080).unwrap(), Area { x: 20, y: 100, width: 400, height: 300 });
        assert!(Area { x: 0, y: 0, width: 20, height: 300 }.within(0, 0, 3440, 1440).is_err());
    }
}
