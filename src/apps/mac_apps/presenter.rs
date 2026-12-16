use super::*;

static LAST: AtomicU32 = AtomicU32::new(0);
pub(crate) fn remember(id: u32) {
    LAST.store(id, Ordering::Relaxed);
}

fn bring_forward(mtm: MainThreadMarker) {
    let last = LAST.load(Ordering::Relaxed);
    let view = STATE.with(|s| {
        let s = s.borrow();
        let c = s.conns.get(&1)?;
        c.windows
            .get(&last)
            .or_else(|| c.windows.values().rev().find(|v| v.window().parentWindow().is_none()))
            .cloned()
    });
    if let Some(view) = view {
        let app = NSApplication::sharedApplication(mtm);
        app.unhide(None);
        let win = view.window();
        if win.isMiniaturized() {
            win.deminiaturize(None);
        }
        win.makeKeyAndOrderFront(None);
        activate(std::process::id() as i32);
    }
}

fn quit_guest() {
    // Do not terminate the presenter: the guest may ask to save or cancel.
    let roots = STATE.with(|s| {
        s.borrow()
            .conns
            .values()
            .flat_map(|c| c.windows.values())
            .filter(|v| v.window().parentWindow().is_none())
            .cloned()
            .collect::<Vec<_>>()
    });
    for v in roots {
        v.send(Out::new(CLOSE_REQUEST).u32(v.ivars().id));
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct GuestDelegate;

    unsafe impl NSObjectProtocol for GuestDelegate {}
    unsafe impl NSApplicationDelegate for GuestDelegate {
        #[unsafe(method(applicationShouldTerminate:))]
        fn terminate(&self, _app:&NSApplication) -> NSApplicationTerminateReply {
            quit_guest();
            NSApplicationTerminateReply::TerminateCancel
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app:&NSApplication, _visible:bool) -> bool {
            bring_forward(self.mtm());
            false
        }
    }
    impl GuestDelegate {
        #[unsafe(method(guestDesktop:))]
        fn desktop(&self,_sender:Option<&AnyObject>) {
            let vm=PRESENTER.get().unwrap().clone();
            std::thread::spawn(move || {send(&format!("mode {vm} desktop"));});
        }
        #[unsafe(method(guestNewWindow:))]
        fn new_window(&self,_sender:Option<&AnyObject>) { new_window(); }
    }
);

fn new_window() {
    let id = LAST.load(Ordering::Relaxed);
    let view = STATE.with(|s| s.borrow().conns.get(&1)?.windows.get(&id).cloned());
    if let Some(v) = view {
        // Ctrl+N in supported Wayland applications, preserving physical modifiers.
        let held = v.ivars().mods.get() & (0x08 | 0x10) != 0;
        if !held {
            v.send_key(29, true);
        }
        v.send_key(49, true);
        v.send_key(49, false);
        if !held {
            v.send_key(29, false);
        }
    }
}

pub(crate) fn native_shortcut(e: &NSEvent) -> bool {
    let f = e.modifierFlags();
    if !is_presenter() || !f.contains(NSEventModifierFlags::Command) {
        return false;
    }
    let key = e
        .charactersIgnoringModifiers()
        .map(|s| s.to_string().to_lowercase())
        .unwrap_or_default();
    if f.intersects(NSEventModifierFlags::Option | NSEventModifierFlags::Shift) {
        return false;
    }
    if f.contains(NSEventModifierFlags::Control) {
        matches!(key.as_str(), "c" | "f")
    } else {
        matches!(key.as_str(), "q" | "w" | "h" | "m" | "n")
    }
}

fn menu(app: &NSApplication, delegate: &GuestDelegate, name: &str, mtm: MainThreadMarker) {
    let bar = NSMenu::new(mtm);
    let section = |label: &str| {
        let root = NSMenuItem::new(mtm);
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(label));
        root.setSubmenu(Some(&menu));
        bar.addItem(&root);
        menu
    };
    let item = |menu: &NSMenu, label: &str, key: &str, action: Sel, custom: bool, control: bool| {
        let itm = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(label),
                Some(action),
                &ns(key),
            )
        };
        if custom {
            unsafe { itm.setTarget(Some(delegate)) };
        }
        if control {
            itm.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Control);
        }
        menu.addItem(&itm);
    };
    let main = section(name);
    item(&main, &format!("Hide {name}"), "h", sel!(hide:), false, false);
    item(&main, "Show VM Desktop", "c", sel!(guestDesktop:), true, true);
    main.addItem(&NSMenuItem::separatorItem(mtm));
    item(&main, &format!("Quit {name}"), "q", sel!(terminate:), false, false);
    let file = section("File");
    item(&file, "New Window", "n", sel!(guestNewWindow:), true, false);
    item(&file, "Close Window", "w", sel!(performClose:), false, false);
    let windows = section("Window");
    item(&windows, "Minimize", "m", sel!(performMiniaturize:), false, false);
    item(&windows, "Enter Full Screen", "f", sel!(toggleFullScreen:), false, true);
    app.setWindowsMenu(Some(&windows));
    app.setMainMenu(Some(&bar));
}

fn handle(req: Request, mtm: MainThreadMarker) -> String {
    let vm = PRESENTER.get().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    match req {
        Request::List => return super::super::list(vm),
        Request::Front => bring_forward(mtm),
        Request::Resize(id, w, h) => return test_resize(vm, id, w, h),
        Request::Png(id, path) => return test_png(vm, id, &path),
        Request::Drop(id, x, y, files) => return super::super::test_drop(vm, id, x, y, files),
        Request::Cursor(path) => return cursor_snap(vm, &path),
        Request::Stats => return take_stats().map(|n| n.to_string()).join(" "),
        Request::Shortcut(key) => {
            // Exercise the exact AppKit key equivalents without posting system-wide events.
            let code = match key.as_str() {
                "n" => 45,
                "w" => 13,
                "q" => 12,
                "h" => 4,
                "m" => 46,
                _ => return "Unknown shortcut\n".into(),
            };
            let Some(window) = app.keyWindow() else {
                return "No key window\n".into();
            };
            let event=NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                objc2_app_kit::NSEventType::KeyDown,NSPoint::new(0.,0.),NSEventModifierFlags::Command,0.,window.windowNumber(),None,&ns(&key),&ns(&key),false,code);
            if !event.is_some_and(|e| app.mainMenu().is_some_and(|menu| menu.performKeyEquivalent(&e))) {
                return "Shortcut not handled\n".into();
            }
        }
    }
    "ok\n".into()
}

fn present(vm: String, scale: u32, name: &str) {
    PRESENTER.set(vm.clone()).unwrap();
    let mtm = MainThreadMarker::new().expect("main");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let delegate: Retained<GuestDelegate> = unsafe { msg_send![GuestDelegate::alloc(mtm), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    menu(&app, &delegate, name, mtm);
    // stdin and stdout are two private socket pairs, never a user-visible endpoint.
    let input = unsafe { File::from_raw_fd(0) };
    let mut commands = unsafe { UnixStream::from_raw_fd(1) };
    let output = input.try_clone().expect("presenter channel");
    let (tx, rx) = mpsc::channel();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.by_vm.insert(vm.clone(), 1);
        s.conns.insert(
            1,
            Conn {
                vm,
                tx,
                _socket: None,
                windows: BTreeMap::new(),
                version: VERSION,
                scale,
                caps: 0,
            },
        );
    });
    std::thread::spawn(move || writer(output, rx));
    // Pictures the GPU drew come as IOSurface ports; any other picture over the socket.
    if let Ok(service) = std::env::var("DESKVM_SURFACES") {
        super::mach::pictures(&service, |id, surface| {
            if LATEST.lock().unwrap().insert((1, id), surface).is_none() {
                DispatchQueue::main().exec_async(move || on_main(1, Msg::Image { id }));
            }
        });
    }
    std::thread::spawn(move || reader(1, input, None, None));
    std::thread::spawn(move || {
        while let Some(packet) = read_packet(&mut commands) {
            let Ok((id, req)) = serde_json::from_slice::<(u64, Request)>(&packet) else {
                break;
            };
            let (tx, rx) = mpsc::channel();
            DispatchQueue::main().exec_async(move || {
                let _ = tx.send(handle(req, MainThreadMarker::new().unwrap()));
            });
            let Ok(reply) = rx.recv() else { break };
            let Ok(packet) = serde_json::to_vec(&(id, reply)) else {
                break;
            };
            if write_packet(&mut commands, &packet).is_err() {
                break;
            }
        }
    });
    app.run();
}

pub(crate) fn run_bundle(args: &[String]) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    if exe.file_name() != Some(std::ffi::OsStr::new(bundle::EXECUTABLE)) {
        return false;
    }
    let Some(contents) = exe.parent().and_then(Path::parent) else {
        return false;
    };
    let Ok(data) = fs::read(contents.join("Resources/Link.json")) else {
        return true;
    };
    let Ok(link) = serde_json::from_slice::<bundle::Link>(&data) else {
        return true;
    };
    if args.first().is_some_and(|s| s == "--present") && args.len() == 3 {
        present(args[1].clone(), args[2].parse().unwrap_or(1), &link.label);
    } else if args.iter().any(|arg| arg == "--focus-only") {
        return true;
    } else if let Err(e) = bundle::open(&link) {
        let mtm = MainThreadMarker::new().unwrap();
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&ns(&format!("Cannot open {}", link.label)));
        alert.setInformativeText(&ns(&e));
        alert.runModal();
    }
    true
}
