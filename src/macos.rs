//! A non-activating recording indicator. All AppKit work stays on iced's main thread.
use objc2::{MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSBox, NSBoxType, NSColor, NSEvent, NSFont, NSPanel, NSScreen,
    NSStatusWindowLevel, NSTextField, NSTitlePosition, NSWindowCollectionBehavior as Behavior,
    NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};
use std::time::{Duration, Instant};

pub const PASTE_ACCESS: &str =
    "Allow Nevisa in Privacy & Security → Accessibility. Paste with Cmd+V.";

// Leave the first request to Core Audio so the system prompt follows a recording action.
pub fn microphone_denied() -> bool {
    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeAudio: &'static NSString;
    }
    // SAFETY: AVCaptureDevice takes an AVMediaType (NSString) and returns NSInteger.
    let authorization: isize = unsafe {
        objc2::msg_send![objc2::class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio]
    };
    matches!(authorization, 1 | 2) // restricted or denied
}

#[derive(Default)]
pub struct Indicator {
    panel: Option<Panel>,
    message: String,
    dismiss_at: Option<Instant>,
}

impl Indicator {
    pub fn update(
        &mut self,
        active: bool,
        finishing: bool,
        level: f32,
        status: &str,
        preview: [u8; 3],
    ) {
        let message = if active {
            self.dismiss_at = None;
            if finishing {
                "Finishing…"
            } else {
                match (level * 5.) as u8 {
                    0 => "Listening   ▏",
                    1 => "Listening   ▂",
                    2 => "Listening   ▄",
                    3 => "Listening   ▆",
                    _ => "Listening   █",
                }
            }
        } else if let Some(deadline) = self.dismiss_at {
            if Instant::now() < deadline {
                return;
            }
            self.dismiss_at = None;
            ""
        } else if self.message.is_empty() || status == "Ready" {
            ""
        } else {
            self.dismiss_at = Some(Instant::now() + Duration::from_secs(4));
            match status {
                "Error • Microphone access denied" => "Allow Microphone in Privacy & Security",
                PASTE_ACCESS => "Allow Accessibility • Cmd+V to paste",
                "Error • No speech detected" | "No speech detected" => {
                    "Hold the shortcut while speaking"
                }
                s if s.starts_with("Error") => "Recording failed • check Nevisa",
                _ => "Open Nevisa to copy the transcript",
            }
        };
        if self.message == message {
            return;
        }
        self.message = message.into();
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if message.is_empty() {
            if let Some(panel) = &self.panel {
                panel.window.orderOut(None);
            }
        } else {
            self.panel
                .get_or_insert_with(|| Panel::new(mtm))
                .show(mtm, message, preview);
        }
    }
}

struct Panel {
    window: Retained<NSPanel>,
    label: Retained<NSTextField>,
    background: Retained<NSBox>,
}

impl Panel {
    fn new(mtm: MainThreadMarker) -> Self {
        let rect = NSRect::new(NSPoint::default(), NSSize::new(200., 44.));
        let window = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect,
            NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setLevel(NSStatusWindowLevel);
        window.setHidesOnDeactivate(false);
        window.setCanHide(false);
        window.setIgnoresMouseEvents(true);
        window.setCollectionBehavior(
            Behavior::CanJoinAllSpaces
                | Behavior::FullScreenAuxiliary
                | Behavior::Transient
                | Behavior::IgnoresCycle,
        );
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        let background = NSBox::initWithFrame(NSBox::alloc(mtm), rect);
        background.setBoxType(NSBoxType::Custom);
        background.setTitlePosition(NSTitlePosition::NoTitle);
        background.setBorderWidth(0.);
        background.setCornerRadius(19.);
        background.setFillColor(&NSColor::colorWithSRGBRed_green_blue_alpha(
            0.06, 0.1, 0.17, 0.96,
        ));
        let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        if let Some(content) = window.contentView() {
            content.addSubview(&background);
            content.addSubview(&label);
        }
        Self {
            window,
            label,
            background,
        }
    }

    fn show(&self, mtm: MainThreadMarker, message: &str, [size, accent, position]: [u8; 3]) {
        let pointer = NSEvent::mouseLocation();
        let screen = NSScreen::screens(mtm)
            .iter()
            .find(|s| {
                let frame = s.frame();
                (frame.origin.x..frame.origin.x + frame.size.width).contains(&pointer.x)
                    && (frame.origin.y..frame.origin.y + frame.size.height).contains(&pointer.y)
            })
            .or_else(|| NSScreen::mainScreen(mtm));
        let Some(screen) = screen else { return };
        let frame = screen.visibleFrame();
        let color = match accent {
            1 => NSColor::colorWithSRGBRed_green_blue_alpha(0.52, 0.82, 1., 1.),
            2 => NSColor::colorWithSRGBRed_green_blue_alpha(0.82, 0.72, 1., 1.),
            _ => NSColor::colorWithSRGBRed_green_blue_alpha(0.47, 0.95, 0.78, 1.),
        };
        self.label.setTextColor(Some(&color));
        self.label
            .setFont(Some(&NSFont::boldSystemFontOfSize(match size {
                1 => 13.,
                2 => 18.,
                _ => 15.,
            })));
        self.label.setStringValue(&NSString::from_str(message));
        self.label.sizeToFit();
        let text = self.label.frame().size;
        let size = NSSize::new(text.width + 36., text.height + 22.);
        let left = frame.origin.x;
        let bottom = frame.origin.y;
        let right = left + frame.size.width - size.width;
        let top = bottom + frame.size.height - size.height;
        let origin = match position {
            1 => NSPoint::new((left + right) / 2., top - 24.),
            2 => NSPoint::new((left + right) / 2., bottom + 24.),
            _ => NSPoint::new(
                (pointer.x + 16.).clamp(left, right.max(left)),
                (pointer.y - size.height - 16.).clamp(bottom, top.max(bottom)),
            ),
        };
        self.window.setContentSize(size);
        self.window.setFrameOrigin(origin);
        self.background
            .setFrame(NSRect::new(NSPoint::default(), size));
        self.label.setFrameOrigin(NSPoint::new(18., 11.));
        if !self.window.isVisible() {
            self.window.orderFrontRegardless();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_tracks_release_and_disappears_after_success() {
        let mut indicator = Indicator::default();
        indicator.update(true, false, 0.3, "Listening…", [0; 3]);
        assert!(indicator.message.contains("Listening"));
        indicator.update(true, true, 0.3, "Listening…", [0; 3]);
        assert!(indicator.message.contains("Finishing"));
        indicator.update(false, false, 0., "Ready", [0; 3]);
        assert!(indicator.message.is_empty());
    }

    #[test]
    fn denied_microphone_is_distinct_from_a_short_press() {
        let mut indicator = Indicator::default();
        for (error, hint) in [
            ("Error • Microphone access denied", "Privacy"),
            ("Error • No speech detected", "Hold"),
            ("Saved in History • no active paste destination", "copy"),
        ] {
            indicator.update(true, false, 0., "Loading model…", [0; 3]);
            indicator.update(false, false, 0., error, [0; 3]);
            assert!(indicator.message.contains(hint), "{}", indicator.message);
        }
    }

    #[test]
    fn failed_paste_gives_temporary_feedback_only_for_dictation() {
        let mut indicator = Indicator::default();
        indicator.update(false, false, 0., PASTE_ACCESS, [0; 3]);
        assert!(indicator.message.is_empty());
        indicator.update(true, true, 0., "Ready", [0; 3]);
        indicator.update(false, false, 0., PASTE_ACCESS, [0; 3]);
        assert!(indicator.message.contains("Cmd+V"));
        indicator.dismiss_at = Some(Instant::now());
        indicator.update(false, false, 0., PASTE_ACCESS, [0; 3]);
        assert!(indicator.message.is_empty());
    }
}
