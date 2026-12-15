// deskvm-coherence KWin script (KWin 5.27 and 6). Loaded by the agent over D-Bus
// (org.kde.KWin /Scripting loadScript). Reports windows to the agent's D-Bus service and takes
// commands from it by long-polling (callDBus with a callback; the agent answers within 10 s).
var SVC = "org.deskvm.Coherence", OBJ = "/Coherence", IFACE = "org.deskvm.Coherence";
var K6 = typeof workspace.windowList === "function";
var alive = true;

function all() { return K6 ? workspace.windowList() : workspace.clientList(); }
function active() { return K6 ? workspace.activeWindow : workspace.activeClient; }
function setActive(w) { if (K6) workspace.activeWindow = w; else workspace.activeClient = w; }
function idOf(w) { return w ? String(w.internalId) : ""; }
function r4(g) { return g ? [Math.round(g.x), Math.round(g.y), Math.round(g.width), Math.round(g.height)] : [0, 0, 0, 0]; }
// The window's content (no server-side decoration, no client-side shadow), in logical units.
function clientRect(w) {
    if (w.clientGeometry !== undefined && w.clientGeometry !== null) return r4(w.clientGeometry);
    // KWin 5.27 has no clientGeometry: the frame minus the decoration is where the frame and the
    // surface (bufferGeometry) overlap. Server-side decoration: the buffer is inside the frame;
    // client-side decoration: the frame is inside the buffer (which adds the shadow).
    var f = r4(w.frameGeometry), b = r4(w.bufferGeometry);
    if (b[2] <= 0 || b[3] <= 0) return f;
    var x0 = Math.max(f[0], b[0]), y0 = Math.max(f[1], b[1]);
    var x1 = Math.min(f[0] + f[2], b[0] + b[2]), y1 = Math.min(f[1] + f[3], b[1] + b[3]);
    if (x1 <= x0 || y1 <= y0) return f;
    return [x0, y0, x1 - x0, y1 - y0];
}
function sz(s) { return s ? [Math.round(s.width), Math.round(s.height)] : [0, 0]; }

function info(w) {
    var t = null;
    try { t = w.transientFor; } catch (e) { }
    var area = null;
    try { area = r4(workspace.clientArea(KWin.MaximizeArea, w)); } catch (e) { }
    return {
        id: idOf(w), title: String(w.caption || ""), cls: String(w.resourceClass || ""),
        desktopFile: String(w.desktopFileName || ""), pid: w.pid || 0,
        frame: r4(w.frameGeometry), client: clientRect(w), buffer: r4(w.bufferGeometry),
        normal: !!w.normalWindow, dialog: !!w.dialog, utility: !!w.utility,
        popup: !!w.popupWindow, menu: !!(w.popupMenu || w.dropdownMenu), tooltip: !!w.tooltip,
        combo: !!w.comboBox, dnd: !!w.dndIcon, desktop: !!w.desktopWindow, dock: !!w.dock,
        notification: !!(w.notification || w.criticalNotification), osd: !!w.onScreenDisplay,
        splash: !!w.splash, special: !!w.specialWindow, appletPopup: !!w.appletPopup,
        toolbar: !!w.toolbar, transient: !!w.transient, parent: idOf(t),
        stack: w.stackingOrder === undefined ? 0 : w.stackingOrder,
        minimized: !!w.minimized, deleted: !!w.deleted, managed: w.managed === undefined ? true : !!w.managed,
        minSize: sz(w.minSize), maxSize: sz(w.maxSize), area: area,
        // Fully maximized (KWin 6; 5.27 scripts cannot tell, so never there). Full screen hides
        // KWin's decoration too, so the agent keeps a window's title-bar flag while it lasts.
        maximized: w.maximizeMode === 3, fullScreen: !!w.fullScreen,
        borderless: !!(typeof options !== "undefined" && options && options.borderlessMaximizedWindows),
        x11: w.windowId ? Number(w.windowId) : 0, noBorder: !!w.noBorder,
        screen: sz(K6 ? workspace.virtualScreenSize : workspace.displaySize),
        active: active() === w, internal: !!w.internalWindow, skipTaskbar: !!w.skipTaskbar, type: w.windowType
    };
}

function send(obj) { callDBus(SVC, OBJ, IFACE, "Event", JSON.stringify(obj)); }
function update(w) { if (w) send({ t: "window", w: info(w) }); }

// Plasma 5.27 (no window streams at the display's scale): the agent asks for `damaged` per
// mirrored window and takes a screenshot each time. One call in flight per window; a change
// during it sends one more when it returns (latest wins, nothing missed).
var dmgOn = {}, dmg = {};
function fireDamage(id) {
    dmg[id] = 1;
    callDBus(SVC, OBJ, IFACE, "Damage", id, function () {
        var again = dmg[id] === 2;
        dmg[id] = 0;
        if (again && dmgOn[id]) fireDamage(id);
    });
}
function damaged(w) {
    var id = idOf(w);
    if (!dmgOn[id]) return;
    if (dmg[id]) { dmg[id] = 2; return; }
    fireDamage(id);
}

var watched = {};
function watch(w) {
    var id = idOf(w);
    if (!id || watched[id]) return;
    watched[id] = true;
    var f = function () { update(w); };
    var names = ["captionChanged", "frameGeometryChanged", "stackingOrderChanged", "minimizedChanged",
        "clientMinimized", "clientUnminimized", "transientChanged", "windowClassChanged",
        "desktopFileNameChanged", "minimizedChanged", "maximizedChanged", "decorationChanged",
        "fullScreenChanged"];
    var seen = {};
    for (var i = 0; i < names.length; i++) {
        var n = names[i];
        if (seen[n]) continue;
        seen[n] = true;
        try { if (w[n] && w[n].connect) w[n].connect(f); } catch (e) { }
    }
    try { if (w.damaged && w.damaged.connect) w.damaged.connect(function () { damaged(w); }); } catch (e) { }
    // The app (its own title bar) or a shortcut started moving the window: the Mac window moves
    // instead. KWin 6 and 5.27 name the signal differently; `move` is false for a resize.
    var moved = function () { if (w.move) send({ t: "moveStart", id: idOf(w) }); };
    var starts = ["interactiveMoveResizeStarted", "clientStartUserMovedResized"];
    for (var j = 0; j < starts.length; j++) {
        try { if (w[starts[j]] && w[starts[j]].connect) { w[starts[j]].connect(moved); break; } } catch (e) { }
    }
    // Pointer moves before the Mac took over moved the KDE window too: keep it on screen, where
    // input reaches it.
    var settled = function () { if (w.moveable !== false && !w.popupWindow) onScreen(w); };
    var ends = ["interactiveMoveResizeFinished", "clientFinishUserMovedResized"];
    for (var k = 0; k < ends.length; k++) {
        try { if (w[ends[k]] && w[ends[k]].connect) { w[ends[k]].connect(settled); break; } } catch (e) { }
    }
}
function added(w) { watch(w); update(w); }
function removed(w) { var id = idOf(w); delete watched[id]; delete dmgOn[id]; delete dmg[id]; send({ t: "removed", id: id }); }
function sendAll() {
    var l = all(), out = [];
    for (var i = 0; i < l.length; i++) { watch(l[i]); out.push(info(l[i])); }
    send({ t: "all", ws: out });
}

if (K6) {
    workspace.windowAdded.connect(added);
    workspace.windowRemoved.connect(removed);
    workspace.windowActivated.connect(function (w) { send({ t: "active", id: idOf(w) }); });
    try { workspace.stackingOrderChanged.connect(function () { sendStack(); }); } catch (e) { }
} else {
    workspace.clientAdded.connect(added);
    workspace.clientRemoved.connect(removed);
    workspace.clientActivated.connect(function (w) { send({ t: "active", id: idOf(w) }); });
}
function sendStack() {
    var l = all(), out = [];
    for (var i = 0; i < l.length; i++) out.push([idOf(l[i]), l[i].stackingOrder === undefined ? 0 : l[i].stackingOrder]);
    send({ t: "stack", s: out });
}

function find(id) {
    var l = all();
    for (var i = 0; i < l.length; i++) if (idOf(l[i]) === id) return l[i];
    return null;
}

// Keep a window's content inside the work area (input can only reach what is on screen).
function onScreen(w) {
    var a, f = w.frameGeometry;
    try { a = workspace.clientArea(KWin.MaximizeArea, w); } catch (e) { return; }
    var x = f.x, y = f.y;
    if (f.x + f.width > a.x + a.width) x = a.x + a.width - f.width;
    if (f.y + f.height > a.y + a.height) y = a.y + a.height - f.height;
    if (x < a.x) x = a.x;
    if (y < a.y) y = a.y;
    if (x !== f.x || y !== f.y) w.frameGeometry = { x: x, y: y, width: f.width, height: f.height };
}

function isMax(w) {
    if (w.maximizeMode !== undefined) return w.maximizeMode !== 0;
    try {
        var a = workspace.clientArea(KWin.MaximizeArea, w), f = w.frameGeometry;
        return f.x === a.x && f.y === a.y && f.width === a.width && f.height === a.height;
    } catch (e) { return false; }
}

function run(c) {
    var w = c.id ? find(c.id) : null;
    if (c.op === "list") { sendAll(); return; }
    if (c.op === "damage") {
        if (c.on) dmgOn[c.id] = true; else delete dmgOn[c.id];
        return;
    }
    if (!w) return;
    if (c.op === "activate") {
        if (w.minimized) w.minimized = false;
        if (w.moveable !== false && !w.popupWindow) onScreen(w);
        setActive(w);
    } else if (c.op === "raise") {
        if (typeof workspace.raiseWindow === "function") workspace.raiseWindow(w);
        else setActive(w);
    } else if (c.op === "resize") {
        if (w.fullScreen) w.fullScreen = false;
        var f = w.frameGeometry, cl = clientRect(w);
        var dw = c.dw !== undefined ? c.dw : f.width - cl[2], dh = c.dh !== undefined ? c.dh : f.height - cl[3];
        var g = { x: f.x, y: f.y, width: c.w + dw, height: c.h + dh };
        if (isMax(w)) {
            // Un-maximizing is a round trip with the app, and it ends at the app's old size:
            // resize once that has happened.
            var once = function () {
                w.frameGeometryChanged.disconnect(once);
                w.frameGeometry = g;
                onScreen(w);
            };
            w.frameGeometryChanged.connect(once);
            w.setMaximize(false, false);
        } else {
            w.frameGeometry = g;
            onScreen(w);
        }
    } else if (c.op === "unminimize") {
        w.minimized = false;
    } else if (c.op === "close") {
        w.closeWindow();
    }
}

function poll() {
    if (!alive) return;
    callDBus(SVC, OBJ, IFACE, "Poll", function (reply) {
        var cmds = [];
        try { cmds = JSON.parse(reply); } catch (e) { print("deskvm-coherence: bad commands " + reply); }
        var acks = [];
        for (var i = 0; i < cmds.length; i++) {
            if (cmds[i].op === "quit") { alive = false; continue; }
            try { run(cmds[i]); } catch (e) { print("deskvm-coherence: " + cmds[i].op + ": " + e); }
            if (cmds[i].seq) acks.push(cmds[i].seq);
        }
        if (acks.length) send({ t: "ack", seqs: acks });
        poll();
    });
}

send({ t: "hello", k6: K6, raise: typeof workspace.raiseWindow === "function" });
sendAll();
poll();
