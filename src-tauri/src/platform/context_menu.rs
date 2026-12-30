//! Native context menu. An `NSMenu` gets the system's menu material (Liquid Glass on
//! macOS 26+), metrics, keyboard handling and accessibility for free, and is not
//! clipped to the panel the way an HTML menu is.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSImage, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
use tauri::Manager;

use super::MenuEntry;
use super::nspanel::PanelExt;

const NOTHING_CHOSEN: isize = -1;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RecopyMenuTarget"]
    #[ivars = Cell<isize>]
    struct MenuTarget;

    unsafe impl NSObjectProtocol for MenuTarget {}

    impl MenuTarget {
        #[unsafe(method(choose:))]
        fn choose(&self, sender: &NSMenuItem) {
            self.ivars().set(sender.tag());
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(NOTHING_CHOSEN));
        unsafe { msg_send![super(this), init] }
    }
}

/// Entries become items tagged with their index; `None` becomes a separator.
fn build_menu(
    mtm: MainThreadMarker,
    entries: &[Option<MenuEntry>],
    target: &MenuTarget,
) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    for (index, entry) in entries.iter().enumerate() {
        let Some(entry) = entry else {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            continue;
        };
        let item = NSMenuItem::new(mtm);
        item.setTitle(&NSString::from_str(&entry.label));
        item.setTag(index as isize);
        item.setEnabled(entry.enabled);
        item.setImage(
            NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(&entry.symbol),
                None,
            )
            .as_deref(),
        );
        unsafe {
            item.setTarget(Some(target));
            item.setAction(Some(sel!(choose:)));
        }
        menu.addItem(&item);
    }
    menu
}

/// Show `entries` at the pointer over the main panel and wait for the choice.
/// Returns the chosen entry's id, or `None` when the menu was dismissed.
pub async fn platform_show_context_menu(
    app: &tauri::AppHandle,
    entries: Vec<Option<MenuEntry>>,
) -> Result<Option<String>, String> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let app_inner = app.app_handle().clone();
    app.run_on_main_thread(move || {
        let chosen = (|| {
            let mtm = MainThreadMarker::new()?;
            let panel = app_inner.get_panel("main").ok()?;
            let target = MenuTarget::new(mtm);
            let menu = build_menu(mtm, &entries, &target);
            // Tracks the menu in a nested run loop; the action has fired by the time it returns.
            panel.pop_up_menu(&menu);
            let index = usize::try_from(target.ivars().get()).ok()?;
            entries.into_iter().nth(index)?.map(|entry| entry.id)
        })();
        let _ = send.send(chosen);
    })
    .map_err(|e| e.to_string())?;
    receive.await.map_err(|e| e.to_string())
}
