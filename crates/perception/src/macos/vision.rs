use objc2::{
    class, msg_send,
    rc::{Allocated, Retained},
    runtime::AnyObject,
};
use objc2_core_foundation::CGRect;
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSDictionary, NSError, NSString};
use skyhand_core::{Element, Observation};

#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {}

/// Vision emits normalized coordinates measured up from the bottom edge.
fn element(frame: CGRect, label: String, obs: &Observation) -> Element {
    let w = obs.width as f64;
    let h = obs.height as f64;
    Element {
        id: obs.elements.len() as u32 + 1,
        role: "OCR".into(),
        label,
        x: (frame.origin.x * w).round() as i32,
        y: ((1. - frame.origin.y - frame.size.height) * h).round() as i32,
        w: (frame.size.width * w).round() as u32,
        h: (frame.size.height * h).round() as u32,
        ..Default::default()
    }
}

pub(super) fn recognize(image: &CGImage, obs: &mut Observation) -> Option<()> {
    // SAFETY: these selectors are the public Vision API for VNRecognizeTextRequest,
    // VNImageRequestHandler, VNRecognizedTextObservation and VNRecognizedText.
    // All Objective-C results are checked for nil. The image and inputs live
    // through synchronous performRequests:error: and its results are retained.
    unsafe {
        let request: Option<Retained<AnyObject>> = msg_send![class!(VNRecognizeTextRequest), new];
        let request = request?;
        let _: () = msg_send![&request, setRecognitionLevel: 1isize];
        let handler: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
        let options = NSDictionary::<NSString, AnyObject>::new();
        let handler: Option<Retained<AnyObject>> =
            msg_send![handler,initWithCGImage:image, options:&*options];
        let handler = handler?;
        let requests = NSArray::from_slice(&[&*request]);
        let mut error = std::ptr::null_mut::<NSError>();
        let success: bool = msg_send![&handler,performRequests:&*requests, error:&mut error];
        if !success {
            return None;
        }
        let results: Option<Retained<NSArray<AnyObject>>> = msg_send![&request, results];
        for result in results?.iter().take(100) {
            let candidates: Option<Retained<NSArray<AnyObject>>> =
                msg_send![&result,topCandidates:1usize];
            let Some(best) = candidates.and_then(|c| c.firstObject()) else {
                continue;
            };
            let text: Option<Retained<NSString>> = msg_send![&best, string];
            let Some(text) = text else {
                continue;
            };
            let frame: CGRect = msg_send![&result, boundingBox];
            obs.elements.push(element(
                frame,
                text.to_string().chars().take(180).collect(),
                obs,
            ));
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};
    #[test]
    #[ignore = "requires a working macOS Vision runtime"]
    fn recognize_synthetic_blank_image() {
        use objc2_core_graphics::{
            CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGImageAlphaInfo,
        };
        let color = CGColorSpace::new_device_rgb().unwrap();
        // SAFETY: a null data pointer requests a Core Graphics-owned pixel buffer.
        let ctx = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                512,
                512,
                8,
                512 * 4,
                Some(&color),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
        .unwrap();
        let image = CGBitmapContextCreateImage(Some(&ctx)).unwrap();
        let mut obs = Observation {
            width: 512,
            height: 512,
            ..Default::default()
        };
        recognize(&image, &mut obs).unwrap();
        assert!(obs.elements.is_empty());
    }

    #[test]
    fn vision_units_map_to_desktop_points() {
        let obs = Observation {
            width: 1000,
            height: 600,
            ..Default::default()
        };
        let e = element(
            CGRect::new(CGPoint::new(0.25, 0.8), CGSize::new(0.12, 0.1)),
            "A".into(),
            &obs,
        );
        assert_eq!((e.x, e.y, e.w, e.h), (250, 60, 120, 60));
    }
}
