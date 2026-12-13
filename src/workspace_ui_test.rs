// Native control-socket test hooks, alongside the existing library dump and input hooks.
use objc2_app_kit::NSEventType;
use objc2_foundation::NSObjectNSDelayedPerforming;
use serde::Deserialize;

thread_local! {
    static HELD_SHORTCUT: RefCell<Option<Retained<NSButton>>> = const { RefCell::new(None) };
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum WorkspaceUiTest {
    Inspect,
    CloseLibrary,
    HomeFilter { index: usize },
    DraftSetup { #[serde(default)] target:Option<String> },
    SwitchShortcut { session: String, run: String, #[serde(default)] hold: bool },
    DeliverShortcut,
    Section { index: usize },
    PresentComparison {
        captured: serde_json::Value,
    },
    Press {
        tag: usize,
    },
    Answer {
        window: isize,
        button: String,
        text: Option<String>,
    },
    Field {
        window: isize,
        tag: isize,
        value: Option<String>,
        choice: Option<usize>,
    },
    Input {
        session: String,
        event: NativeEvent,
    },
    CheckReset {
        session: String,
    },
    ResetReply {
        session: String,
        version: i64,
        window: u32,
        generation: u64,
    },
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum NativeEvent {
    Click {
        x: f64,
        y: f64,
        timestamp: Option<f64>,
    },
    Key {
        code: u16,
        down: bool,
        flags: usize,
        timestamp: Option<f64>,
    },
    Modifiers {
        flags: usize,
        timestamp: Option<f64>,
    },
    Shortcut {
        code: u16,
        flags: usize,
        timestamp: Option<f64>,
    },
    Blur,
    Close,
}
fn descendants(view: &NSView) -> Vec<Retained<NSView>> {
    let mut views = Vec::new();
    for child in view.subviews().iter() {
        views.extend(descendants(&child));
        views.push(child);
    }
    views
}
impl Manager {
    fn visible_shortcut_buttons(&self) -> Vec<Retained<NSButton>> {
        if !self.window().isVisible() || self.ivars().sidebar.get().unwrap().isHidden() { return Vec::new(); }
        if personal_hub::home::selected() { return personal_hub::home::shortcuts(); }
        let switcher = self.ivars().workspace_switcher.borrow();
        let Some(s) = switcher.as_ref().filter(|s| !s.scroll.isHidden()) else { return Vec::new() };
        s.list.subviews().iter().filter_map(|v| v.downcast::<NSButton>().ok()).collect()
    }


    fn workspace_ui_test(&self, json: &str) -> String {
        let result = serde_json::from_str::<WorkspaceUiTest>(json)
            .map_err(|e| e.to_string())
            .and_then(|request| self.drive_workspace_ui(request));
        let response = match result {
            Ok(value) => serde_json::json!({"ok":true,"result":value}),
            Err(error) => serde_json::json!({"ok":false,"error":error}),
        };
        response.to_string() + "\n"
    }
    fn drive_workspace_ui(&self, request: WorkspaceUiTest) -> Result<serde_json::Value, String> {
        use serde_json::json;
        match request {
            WorkspaceUiTest::DraftSetup{target} => {
                let button=personal_hub::home::draft_button(target.as_deref()).ok_or("Open Workspaces or New Workspace.")?;
                unsafe {button.performSelector_withObject_afterDelay(sel!(performClick:),None,0.01);}
                Ok(json!({"scheduled":true}))
            }
            WorkspaceUiTest::HomeFilter { index } => {
                let b = personal_hub::home::filter_button(index).ok_or("Workspace filters are unavailable.")?;
                unsafe { b.performClick(None) };
                Ok(json!({"selected":index}))
            }
            WorkspaceUiTest::CloseLibrary => {
                self.window().performClose(None);
                Ok(json!({"library_visible":self.window().isVisible()}))
            }
            WorkspaceUiTest::PresentComparison { captured } => {
                // Replay a real owner result after a fixture-induced delay. The
                // production presenter must recheck both leases before display.
                if !captured.is_object()
                    || !["left", "right"].iter().all(|key| {
                        let s = &captured[key]["workspace"];
                        captured[key].is_object()
                            && s["session"].as_str().is_some()
                            && s["version"].as_i64().is_some()
                    })
                {
                    return Err("Expected a captured comparison.".into());
                }
                self.defer_activity_reply(ActivityReply::Comparison(captured));
                Ok(json!({"scheduled":true}))
            }
            WorkspaceUiTest::Section { index } => {
                if index > 2 { return Err("Unknown section.".into()); }
                if self.ivars().sidebar.get().unwrap().isHidden() || !self.window().isVisible() {
                    return Err("Workspace navigation is not visible.".into());
                }
                if index == 2 || self.ivars().activity.borrow().as_ref().is_some_and(|p|p.page==LibraryPage::Connections && p.visible()) || personal_hub::home::selected() {
                    let button = self.ivars().home_links.borrow().as_ref()
                        .and_then(|links|links.subviews().iter().find_map(|v|v.downcast::<NSButton>().ok().filter(|b|b.tag()==5)))
                        .ok_or("Settings unavailable.")?;
                    unsafe {button.performClick(None)};
                    let item=personal_hub::home::settings_item(index==2).ok_or("Settings item unavailable.")?;
                    unsafe {item.performClick(None)};
                    if index==2{return Ok(json!({"selected":index}));}
                }
                let tabs = self.ivars().activity.borrow().as_ref()
                    .filter(|p| p.visible() && p.link.is_none())
                    .and_then(|p| p.content.subviews().iter().find_map(|v| v.downcast::<NSSegmentedControl>().ok()))
                    .ok_or("Workspace tabs are not visible.")?;
                tabs.setSelectedSegment(index as isize);
                self.workspace_tab(sel!(workspaceTab:), &tabs);
                Ok(json!({"selected":index}))
            }
            WorkspaceUiTest::SwitchShortcut { session, run, hold } => {
                let id = format!("{session}/{run}");
                let button = self.visible_shortcut_buttons().into_iter().find(|b| b.identifier().is_some_and(|i| i.to_string()==id))
                    .ok_or("Workspace shortcut is unavailable.")?;
                if hold {
                    HELD_SHORTCUT.with(|s| *s.borrow_mut() = Some(button));
                } else {
                    unsafe { button.performClick(None) };
                }
                Ok(json!({"delivered":!hold}))
            }
            WorkspaceUiTest::DeliverShortcut => {
                let button = HELD_SHORTCUT.with(|s| s.borrow_mut().take()).ok_or("No held shortcut.")?;
                unsafe { button.performClick(None) };
                Ok(json!({"delivered":true}))
            }
            WorkspaceUiTest::Inspect => {
                let mut actions = Vec::new();
                let mut activity_text = Vec::new();
                let mut page = if personal_hub::home::selected() {"home"} else {"personal"};
                let mut detail_id: Option<String> = None;
                let mut scoped = false;
                let mut more = false;
                if let Some(panel) = self
                    .ivars()
                    .activity
                    .borrow()
                    .as_ref()
                    .filter(|p| p.visible())
                {
                    scoped = panel.link.is_some();
                    more = panel.more;
                    page = if scoped { "link" } else {
                        match &panel.page {
                            LibraryPage::Live => "live", LibraryPage::History => "history",
                            LibraryPage::Connections => "connections",
                            LibraryPage::Detail(id) => { detail_id=Some(id.clone()); "detail" }
                        }
                    };
                    for view in panel.content.subviews().iter() {
                        if let Some(label) = view.downcast_ref::<NSTextField>() {
                            if !label.isEditable() {
                                activity_text.push(label.stringValue().to_string());
                            }
                        }
                        if let Some(button) = view.downcast_ref::<NSButton>() {
                            if let Some(target) = panel.actions.get(button.tag() as usize) {
                                let viewport = panel.scroll.contentView().bounds();
                                let frame = button.frame();
                                let in_view = frame.origin.x >= viewport.origin.x && frame.origin.y >= viewport.origin.y
                                    && frame.origin.x + frame.size.width <= viewport.origin.x + viewport.size.width
                                    && frame.origin.y + frame.size.height <= viewport.origin.y + viewport.size.height;
                                actions.push(json!({"in_view":in_view,"tag":button.tag(),"label":button.title().to_string(),
                                    "enabled":button.isEnabled(),"session":target.0,"action":target.2,"version":target.1}));
                            }
                        }
                    }
                }
                let browsers = self.ivars().workspace_browsers.borrow().iter().map(|(id,p)| {
                    json!({"session":id,"visible":p.window.isVisible(),"title":p.window.title().to_string(),
                        "version":p.view.ivars().version.get(),"human":p.view.ivars().human.get(),
                        "input_paused":p.view.ivars().reset.get().is_some(),
                        "input_error":p.view.ivars().input_error.borrow().as_deref(),
                        "enabled_at":p.view.ivars().enabled_at.get(),"sequence":p.sequence,
                        "width":p.view.bounds().size.width,"height":p.view.bounds().size.height})
                }).collect::<Vec<_>>();
                let modal = NSApplication::sharedApplication(self.mtm())
                    .modalWindow()
                    .map(|window| {
                        let views = window
                            .contentView()
                            .map(|v| descendants(&v))
                            .unwrap_or_default();
                        let buttons = views
                            .iter()
                            .filter_map(|v| v.downcast_ref::<NSButton>())
                            .map(|b| b.title().to_string())
                            .collect::<Vec<_>>();
                        let text = views.iter().filter_map(|v| {
                            if let Some(t) = v.downcast_ref::<NSTextView>() {
                                Some(t.string().to_string())
                            } else { v.downcast_ref::<NSTextField>().filter(|f| !f.isEditable()).map(|f| f.stringValue().to_string()) }
                        }).collect::<Vec<_>>();
                        let fields = views.iter().filter_map(|v| {
                            if let Some(p) = v.downcast_ref::<NSPopUpButton>() {
                                Some(json!({"tag":p.tag(),"choice":p.indexOfSelectedItem()}))
                            } else { v.downcast_ref::<NSTextField>().filter(|f| f.isEditable()).map(|f| json!({"tag":f.tag(),"value":f.stringValue().to_string()})) }
                        }).collect::<Vec<_>>();
                        let save_panel = window.downcast_ref::<objc2_app_kit::NSSavePanel>()
                            .map(|p| json!({"name":p.nameFieldStringValue().to_string(),"directory":p.directoryURL().and_then(|u|u.path()).map(|s|s.to_string())}));
                        let review_page=views.iter().filter_map(|v|v.downcast_ref::<NSScrollView>())
                            .filter(|v|!v.isHidden()).filter_map(|v|v.identifier())
                            .map(|s|s.to_string()).find(|s|s.starts_with("review-"));
                        json!({"review_page":review_page,"window":window.windowNumber(),"buttons":buttons,"text":text,"fields":fields,"save_panel":save_panel})
                    });
                let shortcuts = self.visible_shortcut_buttons().iter()
                    .map(|b| json!({"id":b.identifier().map(|id|id.to_string()),"label":b.title().to_string()}))
                    .collect::<Vec<_>>();
                Ok(json!({"workspace_shortcuts":shortcuts,"actions":actions,"browsers":browsers,"modal":modal,"activity_text":activity_text,"page":page,"selected_workspace":detail_id,"scoped":scoped,"more":more,"library_visible":self.window().isVisible(),"sidebar_visible":!self.ivars().sidebar.get().unwrap().isHidden()}))
            }
            WorkspaceUiTest::CheckReset { session } => {
                let all = self.ivars().workspace_browsers.borrow();
                let p = all.get(&session).ok_or("Viewer unavailable.")?;
                let v = p.view.ivars();
                if !v.human.get() || v.reset.get().is_some() {
                    return Err("An idle human input lease is required.".into());
                }
                let reset = crate::workspace_input::Reset {
                    version: v.version.get(),
                    window: v.window_id.get(),
                    generation: v.generation.get() + 1,
                };
                v.generation.set(reset.generation);
                v.reset.set(Some(reset));
                let modifiers = v.modifiers.get();
                p.view.finish_reset(
                    reset,
                    Err("Simulated missing release acknowledgment.".into()),
                );
                for stale in [
                    crate::workspace_input::Reset {
                        generation: reset.generation - 1,
                        ..reset
                    },
                    crate::workspace_input::Reset {
                        version: reset.version - 1,
                        ..reset
                    },
                    crate::workspace_input::Reset {
                        window: reset.window + 1,
                        ..reset
                    },
                ] {
                    p.view.finish_reset(stale, Ok(()));
                    if v.reset.get() != Some(reset) || v.modifiers.get() != modifiers {
                        return Err("Stale reset altered native input state.".into());
                    }
                }
                Ok(
                    json!({"version":reset.version,"window":reset.window,"generation":reset.generation}),
                )
            }
            WorkspaceUiTest::ResetReply {
                session,
                version,
                window,
                generation,
            } => {
                let all = self.ivars().workspace_browsers.borrow();
                let p = all.get(&session).ok_or("Viewer unavailable.")?;
                p.view.finish_reset(
                    crate::workspace_input::Reset {
                        version,
                        window,
                        generation,
                    },
                    Ok(()),
                );
                Ok(json!({"submitted":true}))
            }
            WorkspaceUiTest::Press { tag } => {
                let panel = self.ivars().activity.borrow();
                let p = panel
                    .as_ref()
                    .filter(|p| p.visible())
                    .ok_or("Activity is closed.")?;
                p.actions.get(tag).ok_or("Stale Activity control.")?;
                let button = p
                    .content
                    .subviews()
                    .iter()
                    .find_map(|v| {
                        v.downcast::<NSButton>()
                            .ok()
                            .filter(|b| b.tag() == tag as isize && b.isEnabled())
                    })
                    .ok_or("Activity control unavailable.")?;
                // Invoke the AppKit action from the run loop so a modal dialog can
                // receive subsequent control-socket requests on the main dispatch queue.
                unsafe {
                    button.performSelector_withObject_afterDelay(sel!(performClick:), None, 0.01);
                }
                Ok(json!({"scheduled":true}))
            }
            WorkspaceUiTest::Field {
                window,
                tag,
                value,
                choice,
            } => {
                let modal = NSApplication::sharedApplication(self.mtm())
                    .modalWindow()
                    .filter(|w| w.windowNumber() == window)
                    .ok_or("Dialog changed.")?;
                let content = modal.contentView().ok_or("Dialog unavailable.")?;
                let views = descendants(&content);
                match (value, choice) {
                    (Some(value),None) if tag==2079=>{
                        let editor=views.iter().filter_map(|v|v.downcast_ref::<NSTextView>())
                            .find(|v|v.isEditable() && v.identifier().is_some_and(|s|s.to_string()=="workspace-code")).ok_or("Code view unavailable.")?;
                        editor.setString(&ns(&value));
                    }
                    (Some(value), None) => {
                        let field = views
                            .iter()
                            .filter_map(|v| v.downcast_ref::<NSTextField>())
                            .find(|f| f.isEditable() && f.tag() == tag)
                            .ok_or("Editable field unavailable.")?;
                        field.setStringValue(&ns(&value));
                    }
                    (None,Some(index)) if tag==2060 && index<4 => {
                        let tabs=views.iter().filter_map(|v|v.downcast_ref::<NSSegmentedControl>())
                            .find(|t|t.tag()==tag).ok_or("Project review unavailable.")?;
                        if index>=tabs.segmentCount() as usize {return Err("Unknown review section.".into());}
                        tabs.setSelectedSegment(index as isize);
                        self.project_review_tab(sel!(projectReviewTab:),tabs);
                    }
                    (None, Some(index)) => {
                        let field = views
                            .iter()
                            .filter_map(|v| v.downcast_ref::<NSPopUpButton>())
                            .find(|p| p.tag() == tag)
                            .ok_or("Choice field unavailable.")?;
                        if index >= field.numberOfItems() as usize {
                            return Err("Choice unavailable.".into());
                        }
                        field.selectItemAtIndex(index as isize);
                        if tag==2040 && field.action()==Some(sel!(vaultSource:)) { self.update_resource_fields(field); }
                        if tag==2040 && field.action()==Some(sel!(brokerAuth:)) { self.update_broker_auth(field); }
                        if tag == 2022 && field.action() == Some(sel!(directDelivery:)) {
                            self.update_direct_fields(field);
                        }
                    }
                    _ => return Err("Supply one field value or choice.".into()),
                }
                Ok(json!({"changed":true}))
            }
            WorkspaceUiTest::Answer {
                window,
                button,
                text,
            } => {
                let modal = NSApplication::sharedApplication(self.mtm())
                    .modalWindow()
                    .filter(|w| w.windowNumber() == window)
                    .ok_or("Dialog changed.")?;
                let view = modal.contentView().ok_or("Dialog unavailable.")?;
                let views = descendants(&view);
                let button = views
                    .iter()
                    .filter_map(|v| v.downcast_ref::<NSButton>())
                    .find(|b| b.title().to_string() == button && b.isEnabled())
                    .ok_or("Dialog button unavailable.")?;
                if let Some(text) = text {
                    let field = views
                        .iter()
                        .filter_map(|v| v.downcast_ref::<NSTextField>())
                        .find(|f| f.isEditable())
                        .ok_or("Dialog has no editable field.")?;
                    field.setStringValue(&ns(&text));
                }
                unsafe {
                    button.performClick(None);
                }
                Ok(json!({"clicked":true}))
            }
            WorkspaceUiTest::Input { session, event } => {
                let all = self.ivars().workspace_browsers.borrow();
                let p = all
                    .get(&session)
                    .filter(|p| p.window.isVisible())
                    .ok_or("Viewer unavailable.")?;
                let now = NSProcessInfo::processInfo().systemUptime();
                let key = |kind, code, flags, timestamp: Option<f64>| {
                    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                        kind, NSPoint::new(0.0,0.0), NSEventModifierFlags(flags),
                        timestamp.unwrap_or(now), p.window.windowNumber(), None, &ns(""), &ns(""), false, code)
                        .ok_or("Could not construct native event.")
                };
                match event {
                    NativeEvent::Close => {
                        p.window.close();
                    }
                    NativeEvent::Blur => {
                        p.view.resignFirstResponder();
                    }
                    NativeEvent::Modifiers { flags, timestamp } => {
                        p.view
                            .flagsChanged(&*key(NSEventType::FlagsChanged, 0, flags, timestamp)?)
                    }
                    NativeEvent::Key {
                        code,
                        down,
                        flags,
                        timestamp,
                    } => {
                        let event = key(
                            if down {
                                NSEventType::KeyDown
                            } else {
                                NSEventType::KeyUp
                            },
                            code,
                            flags,
                            timestamp,
                        )?;
                        if down {
                            p.view.keyDown(&event);
                        } else {
                            p.view.keyUp(&event);
                        }
                    }
                    NativeEvent::Shortcut {
                        code,
                        flags,
                        timestamp,
                    } => {
                        p.window.makeKeyAndOrderFront(None);
                        p.window.makeFirstResponder(Some(&p.view));
                        let accepted = p.view.performKeyEquivalent(&*key(
                            NSEventType::KeyDown,
                            code,
                            flags,
                            timestamp,
                        )?);
                        return Ok(
                            json!({"accepted":accepted,"key_window":p.window.isKeyWindow()}),
                        );
                    }
                    NativeEvent::Click { x, y, timestamp } => {
                        let location = p.view.convertPoint_toView(NSPoint::new(x, y), None);
                        let event=NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                            NSEventType::LeftMouseDown,location,NSEventModifierFlags::empty(),timestamp.unwrap_or(now),
                            p.window.windowNumber(),None,0,1,1.0).ok_or("Could not construct native event.")?;
                        p.view.mouseDown(&event);
                    }
                }
                Ok(json!({"submitted":true}))
            }
        }
    }
}
