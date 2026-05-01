#![allow(unexpected_cfgs)]

#[cfg(target_os = "macos")]
use cocoa::{
    appkit::{
        NSApp, NSApplication, NSButton, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    },
    base::{id, nil, YES},
    foundation::{NSAutoreleasePool, NSString},
};
#[cfg(target_os = "macos")]
use objc::declare::ClassDecl;
#[cfg(target_os = "macos")]
use objc::{
    class, msg_send,
    runtime::{Class, Object, Sel},
    sel, sel_impl,
};
#[cfg(target_os = "macos")]
use std::{path::PathBuf, process::Command, sync::Once};

#[cfg(target_os = "macos")]
static INSTALL_ONCE: Once = Once::new();
#[cfg(target_os = "macos")]
static CLASS_ONCE: Once = Once::new();
#[cfg(target_os = "macos")]
static mut STATUS_ITEM: id = nil;
#[cfg(target_os = "macos")]
static mut STATUS_TARGET: id = nil;
#[cfg(target_os = "macos")]
static mut STATUS_MENU: id = nil;
#[cfg(target_os = "macos")]
static mut STATUS_IMAGE: id = nil;

#[cfg(target_os = "macos")]
fn assets_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(resources) = exe
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.join("Resources"))
        {
            if resources.exists() {
                return resources;
            }
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets")
}

#[cfg(target_os = "macos")]
fn current_app_bundle() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|exe| {
        exe.ancestors()
            .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("app"))
            .map(PathBuf::from)
    })
}

#[cfg(target_os = "macos")]
fn reopen_current_app() {
    let mut cmd = Command::new("open");
    if let Some(bundle) = current_app_bundle() {
        cmd.arg(bundle);
    } else {
        cmd.arg("-a").arg("VideoUnbox");
    }
    let _ = cmd.spawn();
}

#[cfg(target_os = "macos")]
fn recent_entries() -> Vec<crate::history_db::PersistedDownload> {
    crate::history_db::load_downloads()
        .unwrap_or_default()
        .into_iter()
        .take(5)
        .collect()
}

#[cfg(target_os = "macos")]
fn truncate_menu_label(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in input.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(target_os = "macos")]
unsafe fn ensure_target_class() -> *const Class {
    let mut cls: *const Class = std::ptr::null();
    CLASS_ONCE.call_once(|| {
        let superclass = class!(NSObject);
        let mut decl = ClassDecl::new("VideoUnboxStatusMenuTarget", superclass)
            .expect("status menu target class");
        decl.add_method(sel!(showApp:), show_app as extern "C" fn(&Object, Sel, id));
        decl.add_method(
            sel!(openDownloads:),
            open_downloads as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(
            sel!(openRecent1:),
            open_recent_1 as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(
            sel!(openRecent2:),
            open_recent_2 as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(
            sel!(openRecent3:),
            open_recent_3 as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(
            sel!(openRecent4:),
            open_recent_4 as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(
            sel!(openRecent5:),
            open_recent_5 as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(
            sel!(showSettings:),
            show_settings as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(
            sel!(showAbout:),
            show_about as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(
            sel!(openSupportFiles:),
            open_support_files as extern "C" fn(&Object, Sel, id),
        );
        decl.add_method(sel!(quitApp:), quit_app as extern "C" fn(&Object, Sel, id));
        decl.add_method(
            sel!(menuNeedsUpdate:),
            menu_needs_update as extern "C" fn(&Object, Sel, id),
        );
        cls = decl.register();
    });
    if cls.is_null() {
        class!(VideoUnboxStatusMenuTarget)
    } else {
        cls
    }
}

#[cfg(target_os = "macos")]
extern "C" fn show_app(_: &Object, _: Sel, _: id) {
    crate::app_view::request_window(crate::app_view::AppPage::Home);
    reopen_current_app();
    unsafe {
        let app = NSApp();
        app.activateIgnoringOtherApps_(YES);
        let _: () = msg_send![app, unhide:nil];
    }
}

#[cfg(target_os = "macos")]
extern "C" fn open_downloads(_: &Object, _: Sel, _: id) {
    let path = crate::settings::AppSettings::load().effective_download_path();
    let _ = std::fs::create_dir_all(&path);
    let _ = Command::new("open").arg(path).spawn();
}

#[cfg(target_os = "macos")]
fn open_recent_index(index: usize) {
    let recent = recent_entries();
    if let Some(item) = recent.get(index) {
        let target_path = PathBuf::from(&item.target_path);
        if target_path.exists() {
            let _ = Command::new("open").arg(target_path).spawn();
            return;
        }
        if let Some(parent) = target_path.parent().filter(|p| p.exists()) {
            let _ = Command::new("open").arg(parent).spawn();
            return;
        }
    }
    crate::app_view::request_window(crate::app_view::AppPage::Home);
    reopen_current_app();
}

#[cfg(target_os = "macos")]
extern "C" fn open_recent_1(_: &Object, _: Sel, _: id) {
    open_recent_index(0);
}

#[cfg(target_os = "macos")]
extern "C" fn open_recent_2(_: &Object, _: Sel, _: id) {
    open_recent_index(1);
}

#[cfg(target_os = "macos")]
extern "C" fn open_recent_3(_: &Object, _: Sel, _: id) {
    open_recent_index(2);
}

#[cfg(target_os = "macos")]
extern "C" fn open_recent_4(_: &Object, _: Sel, _: id) {
    open_recent_index(3);
}

#[cfg(target_os = "macos")]
extern "C" fn open_recent_5(_: &Object, _: Sel, _: id) {
    open_recent_index(4);
}

#[cfg(target_os = "macos")]
extern "C" fn show_settings(_: &Object, _: Sel, _: id) {
    crate::app_view::request_window(crate::app_view::AppPage::Settings);
    reopen_current_app();
}

#[cfg(target_os = "macos")]
extern "C" fn show_about(_: &Object, _: Sel, _: id) {
    unsafe {
        let app = NSApp();
        app.activateIgnoringOtherApps_(YES);
        let _: () = msg_send![app, orderFrontStandardAboutPanel:nil];
    }
}

#[cfg(target_os = "macos")]
extern "C" fn open_support_files(_: &Object, _: Sel, _: id) {
    let support_path = crate::platform::app_support_dir();
    let _ = std::fs::create_dir_all(&support_path);
    let _ = Command::new("open").arg(support_path).spawn();
}

#[cfg(target_os = "macos")]
extern "C" fn quit_app(_: &Object, _: Sel, _: id) {
    unsafe {
        let app = NSApp();
        let _: () = msg_send![app, terminate:nil];
    }
}

#[cfg(target_os = "macos")]
unsafe fn set_app_icon() {
    let icon_path = assets_dir().join("app_icon_1024.png");
    if !icon_path.exists() {
        return;
    }
    let app = NSApp();
    let path = NSString::alloc(nil).init_str(&icon_path.to_string_lossy());
    let image = NSImage::alloc(nil).initWithContentsOfFile_(path);
    if image != nil {
        app.setApplicationIconImage_(image);
    }
}

#[cfg(target_os = "macos")]
unsafe fn install_status_item() {
    let status_bar = NSStatusBar::systemStatusBar(nil);
    let item = status_bar.statusItemWithLength_(-1.0);
    let _: id = msg_send![item, retain];
    let button = item.button();

    let icon_path = assets_dir().join("statusbarTemplate.png");
    button.setTitle_(NSString::alloc(nil).init_str(""));
    let _: () = msg_send![button, setToolTip: NSString::alloc(nil).init_str("VideoUnbox")];
    let symbol_name = NSString::alloc(nil).init_str("square.and.arrow.down");
    let symbol_image: id = msg_send![
        class!(NSImage),
        imageWithSystemSymbolName: symbol_name
        accessibilityDescription: nil
    ];
    if symbol_image != nil {
        let _: () = msg_send![symbol_image, setTemplate: YES];
        let _: id = msg_send![symbol_image, retain];
        button.setImage_(symbol_image);
        STATUS_IMAGE = symbol_image;
    } else if icon_path.exists() {
        let path = NSString::alloc(nil).init_str(&icon_path.to_string_lossy());
        let image = NSImage::alloc(nil).initWithContentsOfFile_(path);
        if image != nil {
            let _: () = msg_send![image, setTemplate: YES];
            let _: id = msg_send![image, retain];
            button.setImage_(image);
            STATUS_IMAGE = image;
        }
    }

    let menu = NSMenu::new(nil).autorelease();
    let _: id = msg_send![menu, retain];
    let target_class = ensure_target_class();
    let target: id = msg_send![target_class, new];
    let _: id = msg_send![target, retain];
    let _: () = msg_send![menu, setDelegate: target];
    rebuild_menu(menu, target);

    item.setMenu_(menu);
    STATUS_ITEM = item;
    STATUS_TARGET = target;
    STATUS_MENU = menu;
}

#[cfg(target_os = "macos")]
unsafe fn clear_menu(menu: id) {
    loop {
        let count: isize = msg_send![menu, numberOfItems];
        if count <= 0 {
            break;
        }
        let _: () = msg_send![menu, removeItemAtIndex: 0isize];
    }
}

#[cfg(target_os = "macos")]
unsafe fn rebuild_menu(menu: id, target: id) {
    clear_menu(menu);

    let title = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("VideoUnbox"),
            sel!(showApp:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    let _: () = msg_send![title, setEnabled: 0u8];
    menu.addItem_(title);
    menu.addItem_(NSMenuItem::separatorItem(nil));

    let recent_submenu = NSMenu::new(nil).autorelease();
    let recent_items = recent_entries();
    let selectors = [
        sel!(openRecent1:),
        sel!(openRecent2:),
        sel!(openRecent3:),
        sel!(openRecent4:),
        sel!(openRecent5:),
    ];
    for (idx, item) in recent_items.iter().enumerate() {
        let recent_item = NSMenuItem::alloc(nil)
            .initWithTitle_action_keyEquivalent_(
                NSString::alloc(nil).init_str(&truncate_menu_label(&item.label, 34)),
                selectors[idx],
                NSString::alloc(nil).init_str(""),
            )
            .autorelease();
        NSMenuItem::setTarget_(recent_item, target);
        recent_submenu.addItem_(recent_item);
    }
    if recent_items.is_empty() {
        let empty_item = NSMenuItem::alloc(nil)
            .initWithTitle_action_keyEquivalent_(
                NSString::alloc(nil).init_str("暂无记录"),
                sel!(showApp:),
                NSString::alloc(nil).init_str(""),
            )
            .autorelease();
        let _: () = msg_send![empty_item, setEnabled: 0u8];
        recent_submenu.addItem_(empty_item);
    }

    let recent_root = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("Recent"),
            sel!(showApp:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    recent_root.setSubmenu_(recent_submenu);
    menu.addItem_(recent_root);

    let more_submenu = NSMenu::new(nil).autorelease();
    let settings_item = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("Settings"),
            sel!(showSettings:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    NSMenuItem::setTarget_(settings_item, target);
    more_submenu.addItem_(settings_item);

    let downloads_item = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("Open Downloads"),
            sel!(openDownloads:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    NSMenuItem::setTarget_(downloads_item, target);
    more_submenu.addItem_(downloads_item);

    let support_item = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("Open Support Files"),
            sel!(openSupportFiles:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    NSMenuItem::setTarget_(support_item, target);
    more_submenu.addItem_(support_item);

    more_submenu.addItem_(NSMenuItem::separatorItem(nil));

    let about_item = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("About VideoUnbox"),
            sel!(showAbout:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    NSMenuItem::setTarget_(about_item, target);
    more_submenu.addItem_(about_item);

    let more_root = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("More"),
            sel!(showApp:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    more_root.setSubmenu_(more_submenu);
    menu.addItem_(more_root);

    menu.addItem_(NSMenuItem::separatorItem(nil));

    let show = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("Open 主窗口"),
            sel!(showApp:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    NSMenuItem::setTarget_(show, target);
    menu.addItem_(show);

    menu.addItem_(NSMenuItem::separatorItem(nil));

    let quit = NSMenuItem::alloc(nil)
        .initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str("Quit"),
            sel!(quitApp:),
            NSString::alloc(nil).init_str(""),
        )
        .autorelease();
    NSMenuItem::setTarget_(quit, target);
    menu.addItem_(quit);
}

#[cfg(target_os = "macos")]
extern "C" fn menu_needs_update(this: &Object, _: Sel, menu: id) {
    unsafe {
        rebuild_menu(menu, this as *const _ as id);
    }
}

#[cfg(target_os = "macos")]
pub fn install() {
    INSTALL_ONCE.call_once(|| unsafe {
        set_app_icon();
        install_status_item();
    });
}

#[cfg(not(target_os = "macos"))]
pub fn install() {}
