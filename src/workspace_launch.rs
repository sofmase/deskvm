//! Deliver an incoming URL when Launch Services starts a second copy of the app.
use super::*;
use std::cell::Cell;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMLinkForwarder"]
    #[ivars = Cell<bool>]
    struct Forwarder;

    unsafe impl NSObjectProtocol for Forwarder {}

    unsafe impl NSApplicationDelegate for Forwarder {
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            if let Some(url) = urls.lastObject() {
                self.ivars().set(true);
                let value = url.absoluteString().map(|s| s.to_string()).unwrap_or_default();
                let canonical = if sandbox::sessions::links::parse(&value).is_ok() {
                    value.as_str()
                } else { "unavailable" };
                let _ = send(&format!("open-workspace {canonical}"));
            }
        }

        #[unsafe(method(applicationDidFinishLaunching:))]
        fn finished(&self, _notification: &NSNotification) {
            if !self.ivars().get() { let _ = send("show-library"); }
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }
    }
);

pub(crate) fn forward() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let this = Forwarder::alloc(mtm).set_ivars(Cell::new(false));
    let delegate: Retained<Forwarder> = unsafe { objc2::msg_send![super(this), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}
