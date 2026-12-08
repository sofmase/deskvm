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
function clientRect(w) {
    if (w.clientGeometry !== undefined && w.clientGeometry !== null) return r4(w.clientGeometry);
    var f = w.frameGeometry, p = w.clientPos, s = w.clientSize;
    if (p !== undefined && s !== undefined && p !== null && s !== null)
        return [Math.round(f.x + p.x), Math.round(f.y + p.y), Math.round(s.width), Math.round(s.height)];
    return r4(f);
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
        active: active() === w
    };
}

function send(obj) { callDBus(SVC, OBJ, IFACE, "Event", JSON.stringify(obj)); }
function update(w) { if (w) send({ t: "window", w: info(w) }); }

var watched = {};
function watch(w) {
    var id = idOf(w);
    if (!id || watched[id]) return;
    watched[id] = true;
    var f = function () { update(w); };
    var names = ["captionChanged", "frameGeometryChanged", "stackingOrderChanged", "minimizedChanged",
        "clientMinimized", "clientUnminimized", "transientChanged", "windowClassChanged",
        "desktopFileNameChanged", "minimizedChanged", "maximizedChanged"];
    var seen = {};
    for (var i = 0; i < names.length; i++) {
        var n = names[i];
        if (seen[n]) continue;
        seen[n] = true;
        try { if (w[n] && w[n].connect) w[n].connect(f); } catch (e) { }
    }
}
function added(w) { watch(w); update(w); }
function removed(w) { var id = idOf(w); delete watched[id]; send({ t: "removed", id: id }); }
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

function run(c) {
    var w = c.id ? find(c.id) : null;
    if (c.op === "list") { sendAll(); return; }
    if (!w) return;
    if (c.op === "activate") {
        if (w.minimized) w.minimized = false;
        if (w.moveable !== false && !w.popupWindow) onScreen(w);
        setActive(w);
    } else if (c.op === "raise") {
        if (typeof workspace.raiseWindow === "function") workspace.raiseWindow(w);
        else setActive(w);
    } else if (c.op === "resize") {
        try { if (w.setMaximize) w.setMaximize(false, false); } catch (e) { }
        if (w.fullScreen) w.fullScreen = false;
        var f = w.frameGeometry, cl = clientRect(w);
        var nw = c.w + (f.width - cl[2]), nh = c.h + (f.height - cl[3]);
        w.frameGeometry = { x: f.x, y: f.y, width: nw, height: nh };
        onScreen(w);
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
