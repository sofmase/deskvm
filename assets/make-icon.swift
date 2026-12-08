// Draws deskvm's app icon (1024×1024 PNG). Run: swift assets/make-icon.swift assets/icon.png
import AppKit

let S: CGFloat = 1024
let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon.png"
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(S), pixelsHigh: Int(S), bitsPerSample: 8,
                           samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                           bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
let ctx = NSGraphicsContext.current!.cgContext
func rgb(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ a: CGFloat = 1) -> CGColor { CGColor(red: r/255, green: g/255, blue: b/255, alpha: a) }
let space = CGColorSpaceCreateDeviceRGB()

// Body: macOS icon grid (824 pt squircle-ish rounded rect, centred), deep indigo → teal.
let body = CGRect(x: 100, y: 100, width: 824, height: 824)
let bodyPath = CGPath(roundedRect: body, cornerWidth: 185, cornerHeight: 185, transform: nil)
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -12), blur: 28, color: rgb(0, 0, 0, 0.35))
ctx.addPath(bodyPath); ctx.setFillColor(rgb(30, 27, 75)); ctx.fillPath()
ctx.restoreGState()
ctx.saveGState()
ctx.addPath(bodyPath); ctx.clip()
let bg = CGGradient(colorsSpace: space, colors: [rgb(36, 32, 96), rgb(58, 52, 160), rgb(24, 150, 170)] as CFArray, locations: [0, 0.55, 1])!
ctx.drawLinearGradient(bg, start: CGPoint(x: 150, y: 924), end: CGPoint(x: 874, y: 100), options: [])
// soft glow top-left
let glow = CGGradient(colorsSpace: space, colors: [rgb(255, 255, 255, 0.18), rgb(255, 255, 255, 0)] as CFArray, locations: [0, 1])!
ctx.drawRadialGradient(glow, startCenter: CGPoint(x: 300, y: 820), startRadius: 0, endCenter: CGPoint(x: 300, y: 820), endRadius: 520, options: [])
ctx.restoreGState()

// A second window behind (a VM among VMs).
let back = CGRect(x: 300, y: 430, width: 500, height: 330)
ctx.addPath(CGPath(roundedRect: back, cornerWidth: 34, cornerHeight: 34, transform: nil))
ctx.setFillColor(rgb(255, 255, 255, 0.22)); ctx.fillPath()

// Front window: frame, title bar with three dots, desktop inside.
let win = CGRect(x: 205, y: 250, width: 560, height: 400)
let winPath = CGPath(roundedRect: win, cornerWidth: 38, cornerHeight: 38, transform: nil)
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -14), blur: 30, color: rgb(10, 8, 40, 0.55))
ctx.addPath(winPath); ctx.setFillColor(rgb(246, 246, 252)); ctx.fillPath()
ctx.restoreGState()
for (i, c) in [rgb(255, 95, 86), rgb(255, 189, 46), rgb(39, 201, 63)].enumerated() {
    ctx.setFillColor(c)
    ctx.fillEllipse(in: CGRect(x: 240 + CGFloat(i) * 42, y: 598, width: 26, height: 26))
}
// screen
let scr = CGRect(x: 228, y: 274, width: 514, height: 304)
let scrPath = CGPath(roundedRect: scr, cornerWidth: 20, cornerHeight: 20, transform: nil)
ctx.saveGState()
ctx.addPath(scrPath); ctx.clip()
let sky = CGGradient(colorsSpace: space, colors: [rgb(20, 22, 54), rgb(40, 60, 130)] as CFArray, locations: [0, 1])!
ctx.drawLinearGradient(sky, start: CGPoint(x: 0, y: 274), end: CGPoint(x: 0, y: 578), options: [])
// hills
ctx.setFillColor(rgb(32, 170, 180, 0.85))
let hill = CGMutablePath()
hill.move(to: CGPoint(x: 228, y: 330))
hill.addCurve(to: CGPoint(x: 742, y: 360), control1: CGPoint(x: 380, y: 470), control2: CGPoint(x: 560, y: 300))
hill.addLine(to: CGPoint(x: 742, y: 274)); hill.addLine(to: CGPoint(x: 228, y: 274)); hill.closeSubpath()
ctx.addPath(hill); ctx.fillPath()
ctx.setFillColor(rgb(90, 210, 200, 0.9))
let hill2 = CGMutablePath()
hill2.move(to: CGPoint(x: 228, y: 300))
hill2.addCurve(to: CGPoint(x: 742, y: 310), control1: CGPoint(x: 450, y: 250), control2: CGPoint(x: 600, y: 420))
hill2.addLine(to: CGPoint(x: 742, y: 274)); hill2.addLine(to: CGPoint(x: 228, y: 274)); hill2.closeSubpath()
ctx.addPath(hill2); ctx.fillPath()
// sun
ctx.setFillColor(rgb(255, 214, 102)); ctx.fillEllipse(in: CGRect(x: 610, y: 470, width: 62, height: 62))
// taskbar
ctx.setFillColor(rgb(12, 12, 30, 0.75)); ctx.fill(CGRect(x: 228, y: 274, width: 514, height: 34))
ctx.setFillColor(rgb(120, 200, 255)); ctx.fillEllipse(in: CGRect(x: 242, y: 281, width: 20, height: 20))
for i in 0..<3 { ctx.setFillColor(rgb(255, 255, 255, 0.55)); ctx.fill(CGRect(x: 280 + CGFloat(i) * 34, y: 285, width: 24, height: 12)) }
ctx.restoreGState()

// Stand: a short neck and base under the window.
ctx.setFillColor(rgb(246, 246, 252, 0.92))
ctx.addPath(CGPath(roundedRect: CGRect(x: 455, y: 200, width: 60, height: 60), cornerWidth: 8, cornerHeight: 8, transform: nil)); ctx.fillPath()
ctx.addPath(CGPath(roundedRect: CGRect(x: 375, y: 186, width: 220, height: 28), cornerWidth: 14, cornerHeight: 14, transform: nil)); ctx.fillPath()

NSGraphicsContext.current = nil
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
print(out)
