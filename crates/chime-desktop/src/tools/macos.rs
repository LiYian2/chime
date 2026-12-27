//! A read-only pasteboard observer. All objects stay within their autorelease pool.
use super::{
    history::MAX_BYTES,
    monitor::{changed_only, read_public},
};
use objc2::{
    rc::{autoreleasepool, Retained},
    runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardContentsOptions, NSPasteboardItem, NSPasteboardTypeString,
};
use objc2_foundation::{NSArray, NSData, NSString};

pub(super) fn open() -> Result<impl FnMut() -> Result<Option<String>, ()>, ()> {
    let generation = || {
        // SAFETY: a read of the general pasteboard's counter on our observer
        // thread. No AppKit object crosses a thread or outlives the pool.
        autoreleasepool(|_| unsafe { NSPasteboard::generalPasteboard().changeCount() })
    };
    Ok(changed_only(generation, || {
        // SAFETY: the retained pasteboard, its item, and immutable arrays
        // remain alive through the copy into the bounded UTF-8 string.
        autoreleasepool(|_| unsafe {
            let board = NSPasteboard::generalPasteboard();
            let count = board.changeCount();
            let items = board.pasteboardItems()?;
            if items.len() != 1 {
                return None;
            }
            let item = items.first()?;
            let formats: Vec<_> = board
                .types()?
                .iter()
                .chain(item.types().iter())
                .map(|kind| kind.to_string())
                .collect();
            read_public(formats.iter().map(String::as_str), || {
                if board.changeCount() != count {
                    return None;
                }
                let data = item.dataForType(NSPasteboardTypeString)?;
                if data.len() > MAX_BYTES {
                    return None;
                }
                std::str::from_utf8(data.bytes()).ok().map(str::to_owned)
            })
        })
    }))
}

fn private_item(text: &str) -> Option<(Retained<NSPasteboardItem>, NSPasteboardContentsOptions)> {
    // SAFETY: this new immutable payload has no owner until the user explicitly
    // copies it. Attach privacy markers before handing the complete item to AppKit.
    unsafe {
        let item = NSPasteboardItem::new();
        for kind in [
            "org.nspasteboard.ConcealedType",
            "org.nspasteboard.TransientType",
        ] {
            if !item.setData_forType(&NSData::with_bytes(&[]), &NSString::from_str(kind)) {
                return None;
            }
        }
        if !item.setString_forType(&NSString::from_str(text), NSPasteboardTypeString) {
            return None;
        }
        Some((
            item,
            NSPasteboardContentsOptions::NSPasteboardContentsCurrentHostOnly,
        ))
    }
}

pub(super) fn copy_text(text: &str) -> Result<(), String> {
    let success = autoreleasepool(|_| {
        let Some((item, options)) = private_item(text) else {
            return false;
        };
        let payload = NSArray::from_vec(vec![ProtocolObject::from_retained(item)]);
        // SAFETY: this runs in the button callback. The retained item conforms
        // to NSPasteboardWriting and remains live for the entire write.
        unsafe {
            let board = NSPasteboard::generalPasteboard();
            board.prepareForNewContentsWithOptions(options);
            board.writeObjects(&payload)
        }
    });
    success
        .then_some(())
        .ok_or_else(|| "无法复制到本机剪贴板".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outgoing_item_is_local_and_concealed_without_using_the_general_pasteboard() {
        // An unowned object with synthetic text. Never ask for any system board.
        autoreleasepool(|_| {
            let (item, options) = private_item("synthetic").unwrap();
            assert!(
                options.contains(NSPasteboardContentsOptions::NSPasteboardContentsCurrentHostOnly)
            );
            // SAFETY: only inspect our retained, isolated fixture.
            unsafe {
                let formats: Vec<_> = item.types().iter().map(|kind| kind.to_string()).collect();
                assert!(formats
                    .iter()
                    .any(|kind| kind == "org.nspasteboard.ConcealedType"));
                assert!(read_public(formats.iter().map(String::as_str), || panic!(
                    "unexpected read"
                ))
                .is_none());
                assert_eq!(
                    item.stringForType(NSPasteboardTypeString)
                        .unwrap()
                        .to_string(),
                    "synthetic"
                );
            }
        });
    }
}
