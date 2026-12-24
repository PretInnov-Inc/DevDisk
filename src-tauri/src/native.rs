/// The few things only macOS's own frameworks can do: move to the Trash and
/// learn where it landed, ask an app to quit, draw an app's icon.
///
/// None of these goes through Finder or AppleScript. Those wait for a
/// permission dialog the user may never see, which looked like a hang.

use objc2::rc::autoreleasepool;
use objc2::AnyThread;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSRunningApplication, NSWorkspace};
use objc2_foundation::{NSDictionary, NSFileManager, NSPoint, NSRect, NSSize, NSString, NSURL};
use std::path::{Path, PathBuf};

fn url(path: &Path) -> Result<objc2::rc::Retained<NSURL>, String> {
    let text = path.to_str().ok_or("the name of this item cannot be read")?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(text)))
}

/// Move one item to the Trash of its own drive. Returns where it is now.
/// Callers must have passed the item through `actions::guard` first.
pub(crate) fn trash(path: &Path) -> Result<PathBuf, String> {
    autoreleasepool(|_| {
        let from = url(path)?;
        let mut landed = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&from, Some(&mut landed))
            .map_err(|e| e.localizedDescription().to_string())?;
        landed
            .and_then(|u| u.path())
            .map(|p| PathBuf::from(p.to_string()))
            .ok_or_else(|| "macOS did not say where the item went".to_string())
    })
}

/// Move an item back. Never replaces anything: macOS refuses if `to` exists.
pub(crate) fn move_item(from: &Path, to: &Path) -> Result<(), String> {
    autoreleasepool(|_| {
        NSFileManager::defaultManager()
            .moveItemAtURL_toURL_error(&*url(from)?, &*url(to)?)
            .map_err(|e| e.localizedDescription().to_string())
    })
}

/// Ask every running copy of an app to quit, as ⌘Q would: it may still show
/// its own "save changes?" question. Returns how many were asked.
pub fn ask_to_quit(bundle_id: &str, app: &Path) -> usize {
    autoreleasepool(|_| {
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(bundle_id))
            .iter()
            // another copy of the same app elsewhere is not ours to close
            .filter(|a| a.bundleURL().and_then(|u| u.path()).map(|p| Path::new(&p.to_string()) == app).unwrap_or(false))
            .filter(|a| a.terminate())
            .count()
    })
}

/// Is this copy of the app open?
pub fn is_open(bundle_id: &str, app: &Path) -> bool {
    autoreleasepool(|_| {
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(bundle_id))
            .iter()
            .any(|a| !a.isTerminated() && a.bundleURL().and_then(|u| u.path()).map(|p| Path::new(&p.to_string()) == app).unwrap_or(false))
    })
}

/// How many other copies of this app are running.
pub fn other_copies(bundle_id: &str) -> usize {
    let me = std::process::id() as i32;
    autoreleasepool(|_| {
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(bundle_id))
            .iter()
            .filter(|a| !a.isTerminated() && a.processIdentifier() != me)
            .count()
    })
}

/// The icon macOS shows for a file, as a PNG of `side` points.
pub fn icon_png(path: &Path, side: f64) -> Option<Vec<u8>> {
    autoreleasepool(|_| {
        let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path.to_str()?));
        icon.setSize(NSSize::new(side, side));
        let mut area = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(side, side));
        let image = unsafe { icon.CGImageForProposedRect_context_hints(&mut area, None, None) }?;
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
        let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
        Some(data.to_vec())
    })
}

/// Keep macOS from slowing this app down while its window is closed.
/// The returned token must stay alive.
pub fn stay_responsive() {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo};
    autoreleasepool(|_| {
        let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &NSString::from_str("Watching disk space"),
        );
        // held for as long as the app runs
        std::mem::forget(token);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_is_a_png() {
        let png = icon_png(Path::new("/System/Applications/Calculator.app"), 64.0).expect("icon");
        assert!(png.starts_with(b"\x89PNG") && png.len() > 200);
    }

    #[test]
    fn moving_never_replaces_anything() {
        let dir = std::env::temp_dir().join(format!("devdisk-move-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), "new").unwrap();
        std::fs::write(dir.join("b"), "old").unwrap();
        assert!(move_item(&dir.join("a"), &dir.join("b")).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("b")).unwrap(), "old");
        move_item(&dir.join("a"), &dir.join("c")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("c")).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
