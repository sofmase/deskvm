// A native view of a single managed Firefox window. All input goes through
// the same owner authorization and guest fence as the activity controls.
use objc2_app_kit::{NSImageScaling, NSImageView};
use objc2_foundation::{NSDataBase64DecodingOptions, NSProcessInfo};
use sessions::window::Input as BrowserInput;

struct BrowserViewIvars {
    input: crate::workspace_input::Queue,
    reset: Cell<Option<crate::workspace_input::Reset>>,
    generation: Cell<u64>,
    input_error: RefCell<Option<String>>,
    version: Cell<i64>,
    window_id: Cell<u32>,
    human: Cell<bool>,
    enabled_at: Cell<f64>,
    logical: Cell<(f64, f64)>,
    modifiers: Cell<usize>,
    pressed: RefCell<std::collections::BTreeSet<u32>>,
}
define_class!(
    #[unsafe(super(NSImageView))]
    #[thread_kind=MainThreadOnly]
    #[name="DeskVMManagedBrowserView"]
    #[ivars=BrowserViewIvars]
    struct BrowserView;
    unsafe impl NSObjectProtocol for BrowserView {}
    unsafe impl NSWindowDelegate for BrowserView {
        #[unsafe(method(windowDidResignKey:))]
        fn lost_focus(&self, _notification:&NSNotification) { self.release_keys(); }
        #[unsafe(method(windowWillClose:))]
        fn closing(&self, _notification:&NSNotification) {
            self.release_keys();
            self.ivars().human.set(false);
        }
    }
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
            self.key(event, true);
        }
        #[unsafe(method(keyUp:))]
        fn key_up(&self,event:&NSEvent){ self.key(event, false); }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self,event:&NSEvent){
            if self.accepts_event(event) { self.modifiers(event.modifierFlags().0); }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self,event:&NSEvent)->objc2::runtime::Bool {
            let me = self as *const Self as *const u8;
            let focused = self.window().is_some_and(|w| w.isKeyWindow()
                && w.firstResponder().is_some_and(|r| Retained::as_ptr(&r) as *const u8 == me));
            if !focused || event.keyCode()==0x32 || !self.accepts_event(event) {
                return objc2::runtime::Bool::NO;
            }
            self.key(event,true);
            objc2::runtime::Bool::YES
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self)->bool {
            self.release_keys();
            true
        }
    }
);
impl BrowserView {
    fn accepts_event(&self, event: &NSEvent) -> bool {
        let v = self.ivars();
        v.human.get()
            && v.reset.get().is_none()
            && v.window_id.get() != 0
            && event.timestamp() >= v.enabled_at.get()
    }
    fn submit(&self, e: &NSEvent, input: BrowserInput) {
        if self.accepts_event(e) {
            let flags =
                crate::keyboard::sync_modifiers(self.ivars().modifiers.get(), e.modifierFlags());
            self.modifiers(flags);
            self.send_input(input);
        }
    }
    fn send_input(&self, input: BrowserInput) {
        let v = self.ivars();
        if v.human.get() && v.reset.get().is_none() {
            if let Err(error) = v.input.send(v.version.get(), v.window_id.get(), input) {
                self.reset_input(v.version.get(), v.window_id.get(), &error);
            }
        }
    }
    fn reset_input(&self, version: i64, window: u32, error: &str) {
        let v = self.ivars();
        if v.version.get() != version || v.window_id.get() != window || v.reset.get().is_some() {
            return;
        }
        let generation = v.generation.get() + 1;
        v.generation.set(generation);
        let reset = crate::workspace_input::Reset {
            version,
            window,
            generation,
        };
        v.reset.set(Some(reset));
        let message = format!("{error} Input paused while held keys are released.");
        *v.input_error.borrow_mut() = Some(message.clone());
        self.show_input_error(&message);
        if let Err(error) = v.input.release(reset) {
            self.finish_reset(reset, Err(error));
        }
    }
    fn finish_reset(&self, reset: crate::workspace_input::Reset, result: Result<(), String>) {
        let v = self.ivars();
        if v.reset.get() != Some(reset)
            || v.version.get() != reset.version
            || v.window_id.get() != reset.window
        {
            return;
        }
        match result {
            Ok(()) => {
                v.pressed.borrow_mut().clear();
                v.modifiers.set(v.modifiers.get() & (1 << 16));
                v.reset.set(None);
                v.input_error.borrow_mut().take();
                v.enabled_at
                    .set(NSProcessInfo::processInfo().systemUptime());
            }
            Err(error) => {
                let message =
                    format!("{error} Input paused. Return control before taking it again.");
                *v.input_error.borrow_mut() = Some(message.clone());
                self.show_input_error(&message);
            }
        }
    }
    fn modifiers(&self, flags: usize) {
        let old = self.ivars().modifiers.replace(flags);
        for (code, pressed) in crate::keyboard::modifier_changes(old, flags) {
            self.send_input(BrowserInput::Key { code, pressed });
        }
    }
    fn key(&self, event: &NSEvent, down: bool) {
        if !self.accepts_event(event) {
            return;
        }
        self.modifiers(crate::keyboard::sync_modifiers(
            self.ivars().modifiers.get(),
            event.modifierFlags(),
        ));
        let Some(code) = crate::apps::evdev_key(event.keyCode()) else {
            return;
        };
        if down {
            if event.isARepeat() {
                return;
            }
            self.send_input(BrowserInput::Key {
                code,
                pressed: true,
            });
            if event
                .modifierFlags()
                .contains(NSEventModifierFlags::Command)
            {
                // AppKit omits keyUp for Command combinations.
                self.send_input(BrowserInput::Key {
                    code,
                    pressed: false,
                });
            } else {
                self.ivars().pressed.borrow_mut().insert(code);
            }
        } else if self.ivars().pressed.borrow_mut().remove(&code) {
            self.send_input(BrowserInput::Key {
                code,
                pressed: false,
            });
        }
    }
    fn release_keys(&self) {
        let keys = std::mem::take(&mut *self.ivars().pressed.borrow_mut());
        for code in keys {
            self.send_input(BrowserInput::Key {
                code,
                pressed: false,
            });
        }
        self.modifiers(self.ivars().modifiers.get() & (1 << 16));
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
            v.pressed.borrow_mut().clear();
            v.modifiers.set(v.modifiers.get() & (1 << 16));
        }
        if v.version.get() != s.version {
            // The ownership transition has already fenced and released old guest input.
            v.reset.set(None);
            v.input_error.borrow_mut().take();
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
            w.setContentAspectRatio(NSSize::new(size.0, size.1 + 46.0 * size.0 / 768.0));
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
            if let Some(error) = v.input_error.borrow().as_deref() {
                self.show_input_error(error);
            }
        }
        Ok(())
    }
}
struct BrowserPanel {
    window: Retained<NSWindow>,
    view: Retained<BrowserView>,
    placeholder: Retained<NSTextField>,
    control: Retained<NSButton>,
    privacy: Retained<NSTextField>,
    target: Option<(i64,bool)>,
    sequence: Option<u64>,
    loading: bool,
    instance: u64,
}
impl Manager {
    // The control belongs to the native window, outside the guest image.
    // Carry the revision the person actually saw through the confirmation.
    fn change_browser_control(&self,sender:&NSButton){
        let target=self.ivars().workspace_browsers.borrow().iter().find_map(|(id,p)|{
            if !p.window.isVisible() || !std::ptr::eq(&*p.control,sender) || !sender.isEnabled(){return None;}
            p.target.map(|(v,h)|(id.clone(),v,h))
        });
        let Some((session,version,human))=target else {return;};
        let Ok(s)=sessions::library_session(&session) else{return;};
        if s.phase!="ready" || s.version!=version || !s.policy.browser || s.retained() || s.active.is_some() {return;}
        let command=if human && s.owner=="human" {
            if !self.confirm("Return this session to the agent?",
                "The agent can use the current page, signed-in session and files. Close anything private before continuing.",
                "Return to agent",false){return;}
            OwnerCommand::Return{session,version,note:String::new()}
        }else if !human && matches!(s.owner.as_str(),"waiting"|"agent"){
            OwnerCommand::Take{session,version}
        }else{return;};
        sender.setEnabled(false);
        std::thread::spawn(move||{
            let outcome=sessions::human(command);
            DispatchQueue::main().exec_async(move||MANAGER.with(|slot|{
                if let Some(m)=slot.get(){
                    if let Err(e)=outcome {m.defer_activity_reply(ActivityReply::Alert{title:"Control unchanged".into(),message:e});}
                    m.refresh_activity();
                    m.refresh_workspace_browsers();
                }
            }));
        });
    }

    fn open_workspace_browser(&self, id: &str) {
        let mtm = self.mtm();
        let mut all = self.ivars().workspace_browsers.borrow_mut();
        if let Some(p) = all.get(id) {
            p.view
                .ivars()
                .enabled_at
                .set(NSProcessInfo::processInfo().systemUptime());
            p.window.makeFirstResponder(Some(&p.view));
            p.window.makeKeyAndOrderFront(None);
            return;
        }
        let Ok(instance) = getrandom::u64() else {
            return;
        };
        let session = id.to_owned();
        let report_session = session.clone();
        let input = crate::workspace_input::Queue::new(
            move |version, window, event| {
                let request = getrandom::u64().map_err(|e| e.to_string())?;
                let result = sessions::human(OwnerCommand::WindowInput {
                    session: session.clone(),
                    version,
                    operation: format!("viewer-{request:016x}"),
                    window,
                    event: event.clone(),
                });
                result.and_then(|r| {
                    if r["status"] == "delivered" {
                        Ok(())
                    } else {
                        Err("Input declined. Refresh the window before trying again.".into())
                    }
                })
            },
            move |outcome| {
                let session = report_session.clone();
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
                            match outcome {
                                crate::workspace_input::Outcome::Failed {
                                    version,
                                    window,
                                    error,
                                } => p.view.reset_input(version, window, &error),
                                crate::workspace_input::Outcome::Released { reset, result } => {
                                    p.view.finish_reset(reset, result)
                                }
                            }
                        }
                    })
                });
            },
        );
        let bounds = rect(0.0, 0.0, 768.0, 576.0);
        let this = BrowserView::alloc(mtm).set_ivars(BrowserViewIvars {
            input,
            reset: Cell::new(None),
            generation: Cell::new(0),
            input_error: RefCell::default(),
            version: Cell::new(0),
            window_id: Cell::new(0),
            human: Cell::new(false),
            enabled_at: Cell::new(f64::INFINITY),
            logical: Cell::new((0.0, 0.0)),
            modifiers: Cell::new(0),
            pressed: RefCell::default(),
        });
        let view: Retained<BrowserView> = unsafe { msg_send![super(this),initWithFrame:bounds] };
        view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.,0.,768.,622.),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&ns("Connecting to Firefox"));
        let placeholder = label("Opening Firefox in this workspace…", 15.0, false, true, mtm);
        placeholder.setAlignment(objc2_app_kit::NSTextAlignment::Center);
        placeholder.setFrame(rect(16.0, 276.0, 736.0, 24.0));
        placeholder.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewMinYMargin
                | NSAutoresizingMaskOptions::ViewMaxYMargin,
        );
        view.addSubview(&placeholder);
        let content=flipped(mtm,rect(0.,0.,768.,622.));
        view.setFrame(rect(0.,46.,768.,576.));
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        content.addSubview(&view);
        let control=make_button("Take control",sel!(browserControl:),self,mtm);
        control.setFrame(rect(582.,8.,174.,30.));
        control.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin|NSAutoresizingMaskOptions::ViewMaxYMargin);
        control.setEnabled(false);
        content.addSubview(&control);
        let privacy=label("Opening workspace…",12.,false,true,mtm);
        privacy.setFrame(rect(16.,14.,555.,20.));
        privacy.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable|NSAutoresizingMaskOptions::ViewMaxYMargin);
        content.addSubview(&privacy);
        window.setContentMinSize(NSSize::new(640.,480.));
        window.setContentView(Some(&content));
        window.setDelegate(Some(ProtocolObject::from_ref(&*view)));
        window.makeFirstResponder(Some(&view));
        window.center();
        window.makeKeyAndOrderFront(None);
        all.insert(
            id.to_owned(),
            BrowserPanel {
                window,
                view,
                placeholder,
                control,privacy,target:None,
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
        // Retain a closed viewer and its input queue until its workspace ends.
        // Reopening must not race old key releases from a second queue.
        for (session, p) in panels.iter_mut().filter(|(_, p)| !p.loading) {
            p.loading = true;
            let id = session.clone();
            let seq = p.sequence;
            let instance = p.instance;
            std::thread::spawn(move || {
                let mut terminal = false;
                let result = (|| {
                    let s = Some(sessions::library_session(&id)?)
                        .filter(|s| {
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs() as i64;
                            s.phase == "ready" && s.expires > now
                        });
                    let Some(s) = s else {
                        terminal = true;
                        return Err("Workspace unavailable.".into());
                    };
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
                        if !p.window.isVisible() && terminal {
                            all.remove(&id);
                            return;
                        }
                        let update = result.and_then(|(s, frame)| {
                            p.view.install(&s, &frame)?;
                            let human=s.owner=="human";
                            let take=matches!(s.owner.as_str(),"waiting"|"agent");
                            let private=s.retained() || s.origin.as_ref().is_some_and(|o|!o.adopted);
                            let enabled=!private && (human||take) && s.active.is_none();
                            p.target=enabled.then_some((s.version,human));
                            p.control.setHidden(private);
                            p.control.setEnabled(enabled);
                            p.control.setTitle(&ns(if human {"Return to agent…"}else{"Take control"}));
                            p.privacy.setStringValue(&ns(if private {"You control this copy."}
                                else if human {"You have control. Agent access is paused. Use only trusted pages."}
                                else if s.owner=="waiting" {"The agent needs your help. Take control to continue."}
                                else if take {"View only. The agent has control."}
                                else {"Changing control…"}));
                            p.placeholder.setHidden(true);
                            p.sequence = frame["sequence"].as_u64();
                            Ok(())
                        });
                        if let Err(e) = update {
                            p.control.setEnabled(false);
                            p.target=None;
                            p.privacy.setStringValue(&ns("Waiting for the workspace…"));
                            p.sequence = None;
                            p.view.release_keys();
                            p.view.ivars().human.set(false);
                            p.view.setImage(None);
                            p.placeholder.setStringValue(&ns(if terminal {
                                "This workspace is unavailable."
                            } else {
                                "Waiting for the workspace window…"
                            }));
                            p.placeholder.setHidden(false);
                            p.view.show_input_error(&e);
                        }
                    })
                });
            });
        }
    }
}
