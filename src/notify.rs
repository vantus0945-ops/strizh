//! Notifications of macOS and the number on the icon in the Dock.

use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
use objc2_user_notifications::*;
use tokio::sync::mpsc::UnboundedSender;

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and there is no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = UnboundedSender<i64>]
    struct Clicks;

    unsafe impl NSObjectProtocol for Clicks {}

    unsafe impl UNUserNotificationCenterDelegate for Clicks {
        /// Without this nothing is shown while the window is in front.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn present(&self, _: &UNUserNotificationCenter, _: &UNNotification, done: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(&self, _: &UNUserNotificationCenter, response: &UNNotificationResponse, done: &block2::DynBlock<dyn Fn()>) {
            if let Ok(chat) = response.notification().request().identifier().to_string().parse() {
                let _ = self.ivars().send(chat);
            }
            done.call(());
        }
    }
);

#[derive(Clone)]
pub struct Notifier(Option<Retained<UNUserNotificationCenter>>);

impl Notifier {
    /// Clicked notifications come back as numbers of chats.
    pub fn new(clicks: UnboundedSender<i64>, quiet: bool) -> Self {
        // Outside of an app bundle the system stops the program instead of answering.
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return Self(None);
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let listener = Clicks::alloc().set_ivars(clicks);
        // SAFETY: a plain init of NSObject.
        let listener: Retained<Clicks> = unsafe { msg_send![super(listener), init] };
        center.setDelegate(Some(ProtocolObject::from_ref(&*listener)));
        std::mem::forget(listener); // the center keeps only a weak reference, and it is needed until the end
        let mut options = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge;
        if quiet {
            options |= UNAuthorizationOptions::Provisional; // the demo must not ask anything
        }
        center.requestAuthorizationWithOptions_completionHandler(
            options,
            &block2::RcBlock::new(|yes: Bool, e: *mut NSError| {
                // SAFETY: the pointer is either null or valid during the call.
                if let Some(e) = unsafe { e.as_ref() } {
                    eprintln!("notifications: allowed {}, {}", yes.as_bool(), e.localizedDescription());
                }
            }),
        );
        Self(Some(center))
    }

    /// One notification for a chat: the next message takes the place of the previous one.
    pub fn show(&self, chat: i64, title: &str, text: &str, sound: bool) {
        let Some(center) = &self.0 else { return };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(text));
        if sound {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&chat.to_string()), &content, None);
        center.addNotificationRequest_withCompletionHandler(
            &request,
            Some(&block2::RcBlock::new(|e: *mut NSError| {
                // SAFETY: the pointer is either null or valid during the call.
                if let Some(e) = unsafe { e.as_ref() } {
                    eprintln!("notification: {}", e.localizedDescription());
                }
            })),
        );
    }

    /// The chat was read, here or on another device.
    pub fn clear(&self, chat: i64) {
        if let Some(center) = &self.0 {
            center.removeDeliveredNotificationsWithIdentifiers(&NSArray::from_retained_slice(&[NSString::from_str(&chat.to_string())]));
        }
    }

    pub fn badge(&self, unread: i32) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let text = (unread > 0).then(|| NSString::from_str(&unread.to_string()));
        NSApplication::sharedApplication(mtm).dockTile().setBadgeLabel(text.as_deref());
    }
}
