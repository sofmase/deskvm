//! KWin side: our D-Bus service (`org.deskvm.Coherence`) and the KWin script that feeds it.
//!
//! The script reports windows with `Event(json)` and fetches commands with `Poll()`, a long
//! poll the service answers as soon as a command is queued (or after 10 s with `[]`; KWin's
//! D-Bus calls time out after 25 s, and a call that fails ends the script's poll loop).

use std::sync::mpsc::Sender;
use std::time::Duration;

use crate::Ev;

pub const SERVICE: &str = "org.deskvm.Coherence";
const PATH: &str = "/Coherence";
const PLUGIN: &str = "deskvm-coherence";
const SCRIPT: &str = include_str!("kwin.js");

struct Svc {
    tx: Sender<Ev>,
    cmds: async_channel::Receiver<String>,
}

#[zbus::interface(name = "org.deskvm.Coherence")]
impl Svc {
    fn event(&self, json: String) {
        let _ = self.tx.send(Ev::Kwin(json));
    }

    /// Plasma 5.27: the window changed (KWin's `damaged`). Answers once its picture is taken
    /// (or after 2 s), so the script has at most one of these in flight per window.
    async fn damage(&self, id: String) {
        let (done, wait) = async_channel::bounded::<()>(1);
        let _ = self.tx.send(Ev::Damage { uuid: id, done });
        futures_lite::future::or(async { wait.recv().await.ok() }, async {
            async_io::Timer::after(Duration::from_secs(2)).await;
            None
        })
        .await;
    }

    async fn poll(&self) -> String {
        let _ = self.tx.send(Ev::KwinPolled);
        let first = futures_lite::future::or(async { self.cmds.recv().await.ok() }, async {
            async_io::Timer::after(Duration::from_secs(10)).await;
            None
        })
        .await;
        let mut v = Vec::new();
        if let Some(c) = first {
            v.push(c);
            while let Ok(c) = self.cmds.try_recv() {
                v.push(c);
            }
        }
        format!("[{}]", v.join(","))
    }
}

/// Commands for the script (JSON objects); `quit` stops its poll loop.
#[derive(Clone)]
pub struct Kwin {
    conn: zbus::blocking::Connection,
    cmds: async_channel::Sender<String>,
}

impl Kwin {
    pub fn start(tx: Sender<Ev>) -> zbus::Result<Kwin> {
        let (ctx, crx) = async_channel::unbounded();
        let conn = zbus::blocking::connection::Builder::session()?
            .name(SERVICE)?
            .serve_at(PATH, Svc { tx, cmds: crx })?
            .build()?;
        Ok(Kwin { conn, cmds: ctx })
    }

    pub fn send(&self, cmd: serde_json::Value) {
        let _ = self.cmds.try_send(cmd.to_string());
    }

    /// (Re)load the script into KWin.
    pub fn load_script(&self) -> Result<(), String> {
        let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
        let path = format!("{dir}/deskvm-coherence-kwin.js");
        std::fs::write(&path, SCRIPT).map_err(|e| format!("write {path}: {e}"))?;
        let call = |method: &str, body: &dyn erased::Body| -> Result<zbus::Message, String> {
            body.call(&self.conn, method).map_err(|e| format!("KWin Scripting.{method}: {e}"))
        };
        // An old copy (previous run of the agent) would keep polling a dead queue.
        let _ = call("unloadScript", &(PLUGIN,));
        let id: i32 = call("loadScript", &(path.as_str(), PLUGIN))?
            .body()
            .deserialize()
            .map_err(|e| format!("loadScript reply: {e}"))?;
        if id < 0 {
            return Err(format!("loadScript returned {id}"));
        }
        call("start", &())?;
        Ok(())
    }

    /// Keep KDE from locking or blanking the screen (Apps mode: there is no KDE screen to
    /// unlock from the Mac). Held until `uninhibit` or until we exit.
    pub fn inhibit(&self) -> Option<u32> {
        let r = self.conn.call_method(
            Some("org.freedesktop.ScreenSaver"),
            "/org/freedesktop/ScreenSaver",
            Some("org.freedesktop.ScreenSaver"),
            "Inhibit",
            &("deskvm-coherence", "deskvm Apps mode: KDE windows are shown on the Mac"),
        );
        match r.and_then(|m| m.body().deserialize::<u32>()) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("deskvm-coherence: ScreenSaver.Inhibit: {e}");
                None
            }
        }
    }

    pub fn uninhibit(&self, cookie: u32) {
        let _ = self.conn.call_method(
            Some("org.freedesktop.ScreenSaver"),
            "/org/freedesktop/ScreenSaver",
            Some("org.freedesktop.ScreenSaver"),
            "UnInhibit",
            &(cookie,),
        );
    }

    pub fn unload_script(&self) {
        self.send(serde_json::json!({"op": "quit"}));
        std::thread::sleep(Duration::from_millis(100));
        let _ = erased::Body::call(&(PLUGIN,), &self.conn, "unloadScript");
    }
}

/// Small helper so `load_script` can call Scripting methods with different argument tuples.
mod erased {
    pub trait Body {
        fn call(&self, conn: &zbus::blocking::Connection, method: &str) -> zbus::Result<zbus::Message>;
    }
    impl<T: serde::Serialize + zbus::zvariant::DynamicType> Body for T {
        fn call(&self, conn: &zbus::blocking::Connection, method: &str) -> zbus::Result<zbus::Message> {
            conn.call_method(Some("org.kde.KWin"), "/Scripting", Some("org.kde.kwin.Scripting"), method, self)
        }
    }
}
