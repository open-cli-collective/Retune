//! Retroamp's own icon in the Dock. The app that contains it has Retune's.
use objc2::{rc::Retained, AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::NSData;

fn image() -> Option<Retained<NSImage>> {
    let file = NSData::with_bytes(include_bytes!("../assets/icon.icns"));
    NSImage::initWithData(NSImage::alloc(), &file)
}

/// Until the program ends: macOS then shows the app's icon again.
pub fn show() {
    if let (Some(thread), Some(image)) = (MainThreadMarker::new(), image()) {
        // SAFETY: There is an image, so it does not matter whether none is allowed.
        unsafe { NSApplication::sharedApplication(thread).setApplicationIconImage(Some(&image)) };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn macos_can_read_the_icon() {
        assert!(super::image().is_some_and(|image| image.isValid()));
    }
}
