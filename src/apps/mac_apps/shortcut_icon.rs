//! Shortcut signing also runs in a CLI and on background workers. AppKit
//! drawing can try to register a GUI application and abort before returning.
//! Compose only in memory. The fallback already is a 1024 px PNG.
use objc2_core_foundation::{
    CFData, CFMutableData, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorRenderingIntent, CGColorSpace,
    CGContext, CGDataProvider, CGImage, CGImageAlphaInfo, CGInterpolationQuality,
};
use std::ffi::c_void;
use std::ptr::{self, NonNull};

const BADGE: &[u8] = include_bytes!("../../../assets/icon.png");
const SIDE: usize = 1024;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageDestinationCreateWithData(
        data: &CFMutableData,
        kind: &CFString,
        count: usize,
        options: *const c_void,
    ) -> Option<NonNull<CFType>>;
    fn CGImageDestinationAddImage(dest: &CFType, image: &CGImage, properties: *const c_void);
    fn CGImageDestinationFinalize(dest: &CFType) -> bool;
}

fn decode(bytes: &[u8]) -> Option<CFRetained<CGImage>> {
    let data = CFData::from_bytes(bytes);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    // The provider retains its CFData. A null decode array selects PNG defaults.
    unsafe {
        CGImage::with_png_data_provider(
            Some(&provider),
            ptr::null(),
            true,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

fn encode(image: &CGImage) -> Option<Vec<u8>> {
    let data = CFMutableData::new(None, 0)?;
    let kind = CFString::from_str("public.png");
    // ImageIO returns an owned CF object. Finish and release the only writer
    // before accessing the output data, including on a failed finalization.
    unsafe {
        let dest = CFRetained::from_raw(CGImageDestinationCreateWithData(
            &data,
            &kind,
            1,
            ptr::null(),
        )?);
        CGImageDestinationAddImage(&dest, image, ptr::null());
        if !CGImageDestinationFinalize(&dest) {
            return None;
        }
    }
    Some(data.to_vec())
}

fn composite(bytes: &[u8]) -> Option<Vec<u8>> {
    // Enforce the same image bounds for on-disk entries as for guest replies.
    if bytes.len() > 24000 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    for field in [bytes.get(16..20)?, bytes.get(20..24)?] {
        if !(1..=256).contains(&u32::from_be_bytes(field.try_into().ok()?)) {
            return None;
        }
    }
    let guest = decode(bytes)?;
    let badge = decode(BADGE)?;
    let space = CGColorSpace::new_device_rgb()?;
    // A null data pointer makes Core Graphics own the pixel allocation.
    let surface = unsafe {
        CGBitmapContextCreate(
            ptr::null_mut(),
            SIDE,
            SIDE,
            8,
            SIDE * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?
    };
    let square = |x, y, width| CGRect::new(CGPoint::new(x, y), CGSize::new(width, width));
    let ctx = Some(&*surface);
    CGContext::clear_rect(ctx, square(0., 0., SIDE as f64));
    CGContext::set_interpolation_quality(ctx, CGInterpolationQuality::High);
    // Twice the original 512-point layout, in a bottom-left coordinate system.
    CGContext::draw_image(ctx, square(56., 56., 912.), Some(&guest));
    CGContext::draw_image(ctx, square(666., 0., 358.), Some(&badge));
    let image = CGBitmapContextCreateImage(ctx)?;
    encode(&image)
}

pub(super) fn artwork(icon: Option<&[u8]>) -> Vec<u8> {
    let guest = icon.and_then(composite);
    let png = guest.as_deref().unwrap_or(BADGE);
    let mut out = Vec::with_capacity(png.len() + 16);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&(png.len() as u32 + 16).to_be_bytes());
    out.extend_from_slice(b"ic10");
    out.extend_from_slice(&(png.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(png);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(icns: &[u8]) {
        assert_eq!(&icns[..4], b"icns");
        assert_eq!(
            u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize,
            icns.len()
        );
        assert_eq!(&icns[8..12], b"ic10");
        assert_eq!(
            u32::from_be_bytes(icns[12..16].try_into().unwrap()) as usize,
            icns.len() - 8
        );
        let png = decode(&icns[16..]).unwrap();
        assert_eq!(CGImage::width(Some(&png)), SIDE);
        assert_eq!(CGImage::height(Some(&png)), SIDE);
    }

    #[test]
    fn signing_with_no_guest_icon_uses_the_original_png() {
        let fallback = artwork(None);
        check(&fallback);
        assert_eq!(&fallback[16..], BADGE);
        assert_eq!(artwork(Some(b"broken")), fallback);
        assert_eq!(artwork(Some(&BADGE[..24])), fallback);
    }

    #[test]
    fn cached_icon_composes_on_a_worker_without_appkit() {
        let space = CGColorSpace::new_device_rgb().unwrap();
        let ctx = unsafe {
            CGBitmapContextCreate(
                ptr::null_mut(),
                32,
                32,
                8,
                128,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
        .unwrap();
        CGContext::set_rgb_fill_color(Some(&ctx), 0.2, 0.6, 0.3, 1.);
        CGContext::fill_rect(
            Some(&ctx),
            CGRect::new(CGPoint::new(0., 0.), CGSize::new(32., 32.)),
        );
        let img = CGBitmapContextCreateImage(Some(&ctx)).unwrap();
        let png = encode(&img).unwrap();
        let result = std::thread::spawn(move || artwork(Some(&png)))
            .join()
            .unwrap();
        check(&result);
        assert_ne!(&result[16..], BADGE);
    }
}
