//! JPEG encoding with the Windows Imaging Component: part of Windows, so no
//! third-party encoder ships in the client.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameEncode, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapEncoderNoCache, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, IPropertyBag2, PROPBAG2};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_R4};
use windows::core::{GUID, PWSTR, w};

use crate::frame::{Bgra, to_bgr24};

/// Same quality as the macOS client's frames.
pub const QUALITY: f32 = 0.7;

pub struct Jpeg {
    factory: IWICImagingFactory,
}

fn err(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
    move |e| format!("jpeg: {what}: {e}")
}

impl Jpeg {
    pub fn new() -> Result<Jpeg, String> {
        // SAFETY: COM is initialized on this thread by win::init.
        let factory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(err("factory"))?;
        Ok(Jpeg { factory })
    }

    pub fn encode(&self, img: &Bgra) -> Result<Vec<u8>, String> {
        let (stride, rows) = to_bgr24(img);
        // SAFETY: every pointer below is valid for its call; COM objects are
        // released when they drop.
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).map_err(err("stream"))?;
            let encoder = self
                .factory
                .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())
                .map_err(err("encoder"))?;
            encoder
                .Initialize(&stream, WICBitmapEncoderNoCache)
                .map_err(err("init"))?;
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            let mut props: Option<IPropertyBag2> = None;
            encoder.CreateNewFrame(&mut frame, &mut props).map_err(err("frame"))?;
            let frame = frame.ok_or("jpeg: no frame")?;
            if let Some(props) = &props {
                let name = w!("ImageQuality");
                let bag = PROPBAG2 {
                    pstrName: PWSTR(name.as_ptr() as *mut u16),
                    ..Default::default()
                };
                let value = VARIANT {
                    Anonymous: VARIANT_0 {
                        Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                            vt: VT_R4,
                            Anonymous: VARIANT_0_0_0 { fltVal: QUALITY },
                            ..Default::default()
                        }),
                    },
                };
                props.Write(1, &bag, &value).map_err(err("quality"))?;
            }
            frame.Initialize(props.as_ref()).map_err(err("frame init"))?;
            frame.SetSize(img.width, img.height).map_err(err("size"))?;
            let mut format: GUID = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format).map_err(err("format"))?;
            if format != GUID_WICPixelFormat24bppBGR {
                return Err("jpeg: encoder refused 24-bit BGR".into());
            }
            frame.WritePixels(img.height, stride, &rows).map_err(err("pixels"))?;
            frame.Commit().map_err(err("frame commit"))?;
            encoder.Commit().map_err(err("commit"))?;

            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME).map_err(err("stat"))?;
            let len = usize::try_from(stat.cbSize).map_err(|_| "jpeg: too large")?;
            stream.Seek(0, STREAM_SEEK_SET, None).map_err(err("seek"))?;
            let mut out = vec![0u8; len];
            let mut read = 0u32;
            stream
                .Read(out.as_mut_ptr().cast(), len as u32, Some(&mut read))
                .ok()
                .map_err(err("read"))?;
            out.truncate(read as usize);
            if out.len() < 4 || out[..2] != [0xFF, 0xD8] {
                return Err("jpeg: encoder wrote no JPEG".into());
            }
            Ok(out)
        }
    }

    pub fn encode_png(&self, img: &Bgra) -> Result<Vec<u8>, String> {
        let stride = img.width.checked_mul(4).ok_or("png: stride overflow")?;
        // SAFETY: valid WIC COM calls on the initialized thread apartment.
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).map_err(err("png stream"))?;
            let encoder = self
                .factory
                .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
                .map_err(err("png encoder"))?;
            encoder
                .Initialize(&stream, WICBitmapEncoderNoCache)
                .map_err(err("png init"))?;
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            encoder
                .CreateNewFrame(&mut frame, std::ptr::null_mut())
                .map_err(err("png frame"))?;
            let frame = frame.ok_or("png: no frame")?;
            frame.Initialize(None).map_err(err("png frame init"))?;
            frame.SetSize(img.width, img.height).map_err(err("png size"))?;
            let mut format: GUID = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut format).map_err(err("png format"))?;
            frame
                .WritePixels(img.height, stride, &img.data)
                .map_err(err("png pixels"))?;
            frame.Commit().map_err(err("png frame commit"))?;
            encoder.Commit().map_err(err("png commit"))?;

            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME).map_err(err("png stat"))?;
            let len = usize::try_from(stat.cbSize).map_err(|_| "png: too large")?;
            stream.Seek(0, STREAM_SEEK_SET, None).map_err(err("png seek"))?;
            let mut out = vec![0u8; len];
            let mut read = 0u32;
            stream
                .Read(out.as_mut_ptr().cast(), len as u32, Some(&mut read))
                .ok()
                .map_err(err("png read"))?;
            out.truncate(read as usize);
            if out.len() < 8 || &out[..8] != b"\x89PNG\r\n\x1a\n" {
                return Err("png: encoder wrote invalid PNG".into());
            }
            Ok(out)
        }
    }

    pub fn decode(&self, bytes: &[u8]) -> Result<Bgra, String> {
        if bytes.len() < 4 || bytes[..2] != [0xFF, 0xD8] {
            return Err("jpeg: input is not a JPEG".into());
        }
        // SAFETY: allocates a moveable HGLOBAL stream holding JPEG bytes, freed automatically by CreateStreamOnHGlobal(true).
        unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| format!("jpeg: alloc: {e}"))?;
            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
                return Err("jpeg: lock failed".into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            let _ = GlobalUnlock(hmem);
            let stream = CreateStreamOnHGlobal(hmem, true).map_err(err("stream"))?;
            let decoder = self
                .factory
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .map_err(err("decoder"))?;
            let frame = decoder.GetFrame(0).map_err(err("get frame"))?;
            let converter = self.factory.CreateFormatConverter().map_err(err("converter"))?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .map_err(err("convert"))?;
            let mut w = 0u32;
            let mut h = 0u32;
            converter.GetSize(&mut w, &mut h).map_err(err("size"))?;
            if w == 0 || h == 0 || w.saturating_mul(h) > 16_000_000 {
                return Err("jpeg: invalid decoded dimensions".into());
            }
            let stride = w * 4;
            let mut data = vec![0u8; (stride as usize) * (h as usize)];
            converter
                .CopyPixels(std::ptr::null(), stride, &mut data)
                .map_err(err("copy pixels"))?;
            Ok(Bgra {
                width: w,
                height: h,
                data,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{DiffKey, FrameDiffTracker};
    use std::time::Instant;

    #[test]
    fn bench_frame_diff_vs_wic_jpeg_encode_1920x1200() {
        let _ = crate::win::init();
        let enc = Jpeg::new().expect("WIC JPEG encoder");
        let w = 1920u32;
        let h = 1200u32;
        let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                data[i] = (x % 255) as u8;
                data[i + 1] = (y % 255) as u8;
                data[i + 2] = ((x ^ y) % 255) as u8;
                data[i + 3] = 255;
            }
        }
        let img = Bgra {
            width: w,
            height: h,
            data,
        };
        let key = DiffKey {
            width: w,
            height: h,
            origin_x: 0,
            origin_y: 0,
            owner_pid: None,
            owner_start: None,
        };
        let mut tracker = FrameDiffTracker::default();
        assert_eq!(tracker.diff(&img, key.clone()), None); // warm baseline

        let mut static_sum = 0.0;
        let iters = 5;
        for _ in 0..iters {
            let t0 = Instant::now();
            assert_eq!(tracker.diff(&img, key.clone()), Some(vec![]));
            static_sum += t0.elapsed().as_secs_f64() * 1000.0;
        }
        let mut changed = img.clone();
        changed.data[(600 * w as usize + 960) * 4] ^= 0xFF;
        let t_chg = Instant::now();
        let rect = tracker.diff(&changed, key.clone());
        let changed_diff_ms = t_chg.elapsed().as_secs_f64() * 1000.0;
        assert!(matches!(rect, Some(ref r) if r.len() == 4));

        let mut enc_sum = 0.0;
        let mut jpeg_len = 0usize;
        for _ in 0..iters {
            let t0 = Instant::now();
            let bytes = enc.encode(&img).expect("encode jpeg");
            enc_sum += t0.elapsed().as_secs_f64() * 1000.0;
            jpeg_len = bytes.len();
        }
        println!(
            "FRAME_BENCH_1920x1200 diff_static_avg_ms={:.2} diff_1px_ms={:.2} wic_jpeg_avg_ms={:.2} jpeg_bytes={}",
            static_sum / iters as f64,
            changed_diff_ms,
            enc_sum / iters as f64,
            jpeg_len
        );
    }
}
