// Disposable macOS GUI test desktop only. Use a local fixture and a clean browser.
// Coordinates are relative to the bottom left of the window, with y negative above it.
import AppKit
import CoreGraphics
import Foundation

let args = CommandLine.arguments
guard (args.count == 3 && args[2] == "size") ||
    (args.count == 6 && ["top", "bottom"].contains(args[2])),
    ["Chrome", "Safari"].contains(args[1]) else {
    print("usage: gesture Chrome|Safari size  OR  gesture Chrome|Safari top|bottom PREFIX X Y")
    exit(2)
}
guard CGPreflightPostEventAccess() else { print("Cannot post events"); exit(3) }
guard CGPreflightScreenCaptureAccess() else { print("Cannot record window"); exit(3) }
let windows = CGWindowListCopyWindowInfo(
    [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID
) as? [[String: Any]] ?? []
guard let window = windows.first(where: { row in
    guard let owner = row[kCGWindowOwnerName as String] as? String,
          let bounds = row[kCGWindowBounds as String] as? [String: CGFloat] else { return false }
    return owner.contains(args[1]) && row[kCGWindowLayer as String] as? Int == 0 &&
        (bounds["Width"] ?? 0) > 400
}), let rect = window[kCGWindowBounds as String] as? [String: CGFloat],
    let x = rect["X"], let y = rect["Y"], let width = rect["Width"], let height = rect["Height"],
    let pid = window[kCGWindowOwnerPID as String] as? Int32,
    NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
else { print("Expected browser in front"); exit(4) }

if args[2] == "size" {
    let app = AXUIElementCreateApplication(pid)
    var obj: CFTypeRef?
    guard AXUIElementCopyAttributeValue(app, kAXFocusedWindowAttribute as CFString, &obj) == .success,
          let data = obj else { print("Cannot access focused window"); exit(5) }
    let win = data as! AXUIElement
    var pos = CGPoint(x: 4, y: 32)
    var size = CGSize(width: 1220, height: 670)
    print(AXUIElementSetAttributeValue(win, kAXPositionAttribute as CFString, AXValueCreate(.cgPoint, &pos)!))
    print(AXUIElementSetAttributeValue(win, kAXSizeAttribute as CFString, AXValueCreate(.cgSize, &size)!))
    exit(0)
}

guard let dx = Double(args[4]), let dy = Double(args[5]),
      dx > 0, dx < width, dy < 0, dy > -height, height > 260 else { exit(2) }
let point = CGPoint(x: x + dx, y: y + height + dy)
let left = Int(max(x + 4, min(point.x - 86, x + width - 210)))
let top = Int(max(y + 90, min(point.y - 85, y + height - 170)))
CGWarpMouseCursorPosition(point)
CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: point,
        mouseButton: .left)?.post(tap: .cghidEventTap)
usleep(120000)

func send(_ delta: Int32, _ phase: Int64, _ momentum: Int64) {
    guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else { exit(4) }
    let wheel = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
                        wheel1: delta, wheel2: 0, wheel3: 0)!
    wheel.location = point
    wheel.setIntegerValueField(.scrollWheelEventIsContinuous, value: 1)
    wheel.setIntegerValueField(.scrollWheelEventScrollPhase, value: phase)
    wheel.setIntegerValueField(.scrollWheelEventMomentumPhase, value: momentum)
    wheel.post(tap: .cghidEventTap)
    usleep(16000)
}

let direction: Int32 = args[2] == "top" ? 1 : -1
if args[3] == "prep" {
    // Detach follow before testing the top of a reversed transcript.
    send(5 * direction, 1, 0)
    for _ in 0..<20 { send(300 * direction, 2, 0) }
    send(0, 4, 0)
    usleep(600000)
    exit(0)
}

let recording = DispatchGroup()
DispatchQueue.global().async(group: recording) {
    for n in 0..<9 {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        proc.arguments = ["-x", "-R", "\(left),\(top),200,156", "-t", "jpg", args[3] + "-\(n).jpg"]
        do { try proc.run() } catch { print(error); exit(6) }
        proc.waitUntilExit()
        if proc.terminationStatus != 0 { exit(6) }
        usleep(45000)
    }
}
usleep(190000)
// Contact uses CGScrollPhase, momentum uses CGMomentumScrollPhase.
send(3 * direction, 1, 0)
for _ in 0..<16 { send(25 * direction, 2, 0) }
send(0, 4, 0)
send(24 * direction, 0, 1)
for i in (1...23).reversed() { send(Int32(i) * direction, 0, 2) }
send(0, 0, 3)
usleep(720000)
recording.wait()
