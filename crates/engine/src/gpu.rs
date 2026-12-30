//! The Direct3D device that capture, decoding and encoding share, on the NVIDIA GPU.

use crate::error::{Error, Result, fail};
use rusty_nvenc::{D3d11Device, D3d11Texture, Encoder, Packet, PixelFormat, TextureFrame};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_RATIONAL};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::core::Interface;

const NVIDIA: u32 = 0x10de;

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub nvenc: D3d11Device,
}

impl Gpu {
    pub fn open() -> Result<Self> {
        // SAFETY: plain Direct3D calls; the raw pointer handed to `from_raw` is live.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            for i in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(i) else { break };
                if adapter.GetDesc1()?.VendorId != NVIDIA {
                    continue;
                }
                let (mut device, mut context) = (None, None);
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
                let (Some(device), Some(context)) = (device, context) else { break };
                let nvenc = D3d11Device::from_raw(device.as_raw())?;
                return Ok(Self { device, context, nvenc });
            }
        }
        fail("Recordy needs an NVIDIA graphics card, and none was found.")
    }
}

/// Turns desktop pixels into the BT.709 video colours that every player expects.
pub struct Converter {
    context: ID3D11VideoContext1,
    device: ID3D11VideoDevice,
    processor: ID3D11VideoProcessor,
    shape: ID3D11VideoProcessorEnumerator,
    input: ID3D11VideoProcessorInputView,
}

impl Converter {
    /// Reads from `from`, a BGRA texture of the given size.
    pub fn new(gpu: &Gpu, from: &ID3D11Texture2D, width: u32, height: u32) -> Result<Self> {
        // SAFETY: plain Direct3D calls with live objects.
        unsafe {
            let device: ID3D11VideoDevice = gpu.device.cast()?;
            let context: ID3D11VideoContext1 = gpu.context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let shape = device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: width,
                InputHeight: height,
                OutputFrameRate: rate,
                OutputWidth: width,
                OutputHeight: height,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            })?;
            let processor = device.CreateVideoProcessor(&shape, 0)?;
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut input = None;
            device.CreateVideoProcessorInputView(from, &shape, &desc, Some(&mut input))?;
            let Some(input) = input else { return fail("The video processor took no picture.") };
            Ok(Self { context, device, processor, shape, input })
        }
    }

    fn output(&self, to: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView> {
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
        let mut view = None;
        // SAFETY: the texture is NV12 and a render target.
        unsafe { self.device.CreateVideoProcessorOutputView(to, &self.shape, &desc, Some(&mut view))? };
        view.ok_or_else(|| Error("The video processor gave no picture.".into()))
    }

    fn convert(&self, to: &ID3D11VideoProcessorOutputView) -> Result<()> {
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(self.input.clone())),
            ..Default::default()
        };
        // SAFETY: the views belong to this processor; the clone in `stream` is dropped once.
        unsafe {
            let result = self.context.VideoProcessorBlt(&self.processor, to, 0, std::slice::from_ref(&stream));
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            Ok(result?)
        }
    }
}

/// Where the next picture comes from.
pub enum Picture<'a> {
    /// The texture that the converter reads.
    Desktop(&'a Converter),
    /// A slice of a decoder's texture array, already in video colours.
    Decoded(&'a ID3D11Texture2D, u32),
}

/// Feeds pictures to the encoder through a ring of textures, so the encoder can keep the last
/// ones while the next is copied.
pub struct Feed {
    encoder: Encoder,
    ring: Vec<D3d11Texture>,
    views: Vec<Option<ID3D11VideoProcessorOutputView>>,
    next: usize,
}

impl Feed {
    pub fn new(gpu: &Gpu, encoder: Encoder) -> Result<Self> {
        let held = encoder.lookahead() as usize + encoder.output_delay() + 2 * encoder.b_frames() as usize + 2;
        let ring = (0..held)
            .map(|_| gpu.nvenc.create_texture(PixelFormat::Nv12, encoder.width(), encoder.height()))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(Self { encoder, views: vec![None; ring.len()], ring, next: 0 })
    }

    pub fn parameter_sets(&self) -> Result<(Vec<u8>, Vec<u8>)> {
        crate::mp4::parameter_sets(&self.encoder.parameter_sets()?).ok_or_else(|| Error("NVENC gave no parameter sets.".into()))
    }

    /// How many places the encoder may hold a picture back.
    pub fn reorder(&self) -> usize {
        self.encoder.b_frames() as usize
    }

    /// Encodes a picture for tick `pts`.
    pub fn push(&mut self, gpu: &Gpu, picture: &Picture, pts: u64, out: &mut impl FnMut(Packet) -> Result<()>) -> Result<()> {
        let to = &self.ring[self.next];
        let raw = to.as_raw();
        // SAFETY: the ring's texture outlives the borrow, and every texture is of one device.
        unsafe {
            let texture = ID3D11Texture2D::from_raw_borrowed(&raw).ok_or_else(|| Error("A texture is gone.".into()))?;
            match picture {
                Picture::Desktop(converter) => {
                    let view = &mut self.views[self.next];
                    if view.is_none() {
                        *view = Some(converter.output(texture)?);
                    }
                    if let Some(view) = view {
                        converter.convert(view)?;
                    }
                }
                Picture::Decoded(from, slice) => {
                    let area = D3D11_BOX { left: 0, top: 0, front: 0, right: to.width(), bottom: to.height(), back: 1 };
                    gpu.context.CopySubresourceRegion(texture, 0, 0, 0, 0, *from, *slice, Some(&area));
                }
            }
        }
        let frame = TextureFrame::new(to, pts);
        while let Err(e) = self.encoder.send_texture(&frame) {
            if !matches!(e, rusty_nvenc::Error::QueueFull) {
                return Err(e.into());
            }
            match self.encoder.receive_packet()? {
                Some(packet) => out(packet)?,
                None => return fail("The encoder is full and gives nothing back."),
            }
        }
        self.next = (self.next + 1) % self.ring.len();
        while let Some(packet) = self.encoder.receive_packet()? {
            out(packet)?;
        }
        Ok(())
    }

    pub fn finish(mut self, out: &mut impl FnMut(Packet) -> Result<()>) -> Result<()> {
        self.encoder.finish()?;
        while let Some(packet) = self.encoder.receive_packet()? {
            out(packet)?;
        }
        Ok(())
    }
}
