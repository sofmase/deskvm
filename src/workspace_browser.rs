// A native view of a single managed Firefox window. All input goes through
// the same owner authorization and guest fence as the activity controls.
use objc2_app_kit::{NSImageScaling, NSImageView};
use objc2_foundation::{NSDataBase64DecodingOptions, NSProcessInfo};
use sessions::window::Input as BrowserInput;

struct BrowserViewIvars {
    input: mpsc::SyncSender<(i64, u32, BrowserInput)>,
    version: Cell<i64>,
    window_id: Cell<u32>,
    human: Cell<bool>,
    enabled_at: Cell<f64>,
    logical: Cell<(f64, f64)>,
}
define_class!(
    #[unsafe(super(NSImageView))]
    #[thread_kind=MainThreadOnly]
    #[name="DeskVMManagedBrowserView"]
    #[ivars=BrowserViewIvars]
    struct BrowserView;
    unsafe impl NSObjectProtocol for BrowserView {}
    impl BrowserView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self)->bool {true}
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self,event:&NSEvent){
            let p=self.convertPoint_fromView(event.locationInWindow(),None);
            let (w,h)=self.ivars().logical.get();
            let bounds=self.bounds();
            let y=if self.isFlipped(){p.y}else{bounds.size.height-p.y};
            self.submit(event,BrowserInput::Click{x:p.x*w/bounds.size.width,y:y*h/bounds.size.height});
        }
        #[unsafe(method(keyDown:))]
        fn key_down(&self,event:&NSEvent){
            if let Some(code)=crate::apps::evdev_key(event.keyCode()){
                self.submit(event,BrowserInput::Key{code,pressed:true});
            }
        }
        #[unsafe(method(keyUp:))]
        fn key_up(&self,event:&NSEvent){
            if let Some(code)=crate::apps::evdev_key(event.keyCode()){
                self.submit(event,BrowserInput::Key{code,pressed:false});
            }
        }
    }
);
impl BrowserView {
    fn submit(&self, e: &NSEvent, input: BrowserInput) {
        let v = self.ivars();
        if v.human.get() && v.window_id.get() != 0 && e.timestamp() >= v.enabled_at.get() {
            if v.input
                .try_send((v.version.get(), v.window_id.get(), input))
                .is_err()
            {
                self.show_input_error("Input queue is full. Return control to release held keys.");
            }
        }
    }
    fn show_input_error(&self, msg: &str) {
        if let Some(w) = self.window() {
            w.setTitle(&ns(&format!("Firefox · {msg}")));
        }
    }
    fn install(&self, s: &sessions::Session, frame: &serde_json::Value) -> Result<(), String> {
        let human = s.owner == "human";
        let v = self.ivars();
        if let Some(encoded) = frame["png"].as_str() {
            let data = NSData::initWithBase64EncodedString_options(
                NSData::alloc(),
                &ns(encoded),
                NSDataBase64DecodingOptions::empty(),
            )
            .ok_or("Invalid window image.")?;
            let image =
                objc2_app_kit::NSImage::initWithData(objc2_app_kit::NSImage::alloc(), &data)
                    .ok_or("Invalid window pixels.")?;
            self.setImage(Some(&image));
        }
        let size = (
            frame["width"].as_u64().ok_or("Missing width.")? as f64,
            frame["height"].as_u64().ok_or("Missing height.")? as f64,
        );
        if size.0 == 0.0 || size.1 == 0.0 {
            return Err("Invalid window dimensions.".into());
        }
        if v.version.get() != s.version || human != v.human.get() {
            v.enabled_at
                .set(NSProcessInfo::processInfo().systemUptime());
        }
        v.logical.set(size);
        v.window_id.set(
            frame["window"]
                .as_u64()
                .ok_or("Missing window reference.")? as u32,
        );
        v.version.set(s.version);
        v.human.set(human);
        if let Some(w) = self.window() {
            w.setContentAspectRatio(NSSize::new(size.0, size.1));
            let controller = match s.owner.as_str() {
                "human" => "You have control",
                "agent" => "Agent has control",
                "waiting" => "Waiting for you",
                _ => "Transferring control",
            };
            w.setTitle(&ns(&format!(
                "{} · {} · {}",
                s.conversation,
                controller,
                frame["title"].as_str().unwrap_or("Firefox")
            )));
        }
        Ok(())
    }
}
struct BrowserPanel {
    window: Retained<NSWindow>,
    view: Retained<BrowserView>,
    sequence: Option<u64>,
    loading: bool,
    instance: u64,
}
impl Manager {
    fn open_workspace_browser(&self, id: &str) {
        let mtm = self.mtm();
        let mut all = self.ivars().workspace_browsers.borrow_mut();
        if let Some(p) = all.get(id).filter(|p| p.window.isVisible()) {
            p.window.makeKeyAndOrderFront(None);
            return;
        }
        let Ok(instance) = getrandom::u64() else {
            return;
        };
        let (input, events) = mpsc::sync_channel(64);
        let session = id.to_owned();
        std::thread::spawn(move || {
            for (version, window, event) in events {
                let Ok(request) = getrandom::u64() else { break };
                let result = sessions::human(OwnerCommand::WindowInput {
                    session: session.clone(),
                    version,
                    operation: format!("viewer-{request:016x}"),
                    window,
                    event,
                });
                if let Err(e) = result.and_then(|r| {
                    if r["status"] == "delivered" {
                        Ok(())
                    } else {
                        Err("Input declined. Refresh the window before trying again.".into())
                    }
                }) {
                    let session = session.clone();
                    DispatchQueue::main().exec_async(move || {
                        MANAGER.with(|m| {
                            if let Some(m) = m.get()
                                && let Some(p) = m
                                    .ivars()
                                    .workspace_browsers
                                    .borrow()
                                    .get(&session)
                                    .filter(|p| p.instance == instance)
                            {
                                p.view.show_input_error(&e);
                            }
                        })
                    });
                }
            }
        });
        let bounds = rect(0.0, 0.0, 768.0, 576.0);
        let this = BrowserView::alloc(mtm).set_ivars(BrowserViewIvars {
            input,
            version: Cell::new(0),
            window_id: Cell::new(0),
            human: Cell::new(false),
            enabled_at: Cell::new(f64::INFINITY),
            logical: Cell::new((0.0, 0.0)),
        });
        let view: Retained<BrowserView> = unsafe { msg_send![super(this),initWithFrame:bounds] };
        view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                bounds,
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&ns("Connecting to Firefox"));
        window.setContentView(Some(&view));
        window.makeFirstResponder(Some(&view));
        window.center();
        window.makeKeyAndOrderFront(None);
        all.insert(
            id.to_owned(),
            BrowserPanel {
                window,
                view,
                sequence: None,
                loading: false,
                instance,
            },
        );
        drop(all);
        self.refresh_workspace_browsers();
    }
    fn refresh_workspace_browsers(&self) {
        let mut panels = self.ivars().workspace_browsers.borrow_mut();
        panels.retain(|_, p| p.window.isVisible());
        for (session, p) in panels.iter_mut().filter(|(_, p)| !p.loading) {
            p.loading = true;
            let id = session.clone();
            let seq = p.sequence;
            let instance = p.instance;
            std::thread::spawn(move || {
                let result = (|| {
                    let s = sessions::activity()?
                        .into_iter()
                        .find(|s| s.session == id)
                        .ok_or("Workspace unavailable.")?;
                    let frame = sessions::human(OwnerCommand::WindowObserve {
                        session: id.clone(),
                        version: s.version,
                        after: seq,
                        image: true,
                    })?;
                    Ok::<_, String>((s, frame))
                })();
                DispatchQueue::main().exec_async(move || {
                    MANAGER.with(|m| {
                        let Some(m) = m.get() else { return };
                        let mut all = m.ivars().workspace_browsers.borrow_mut();
                        let Some(p) = all.get_mut(&id).filter(|p| p.instance == instance) else {
                            return;
                        };
                        p.loading = false;
                        let update = result.and_then(|(s, frame)| {
                            p.view.install(&s, &frame)?;
                            p.sequence = frame["sequence"].as_u64();
                            Ok(())
                        });
                        if let Err(e) = update {
                            p.sequence = None;
                            p.view.ivars().human.set(false);
                            p.view.setImage(None);
                            p.view.show_input_error(&e);
                        }
                    })
                });
            });
        }
    }
}
