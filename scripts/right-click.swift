import CoreGraphics
import Foundation
// A right (secondary) click at (x, y) in global points: Rune's on_secondary_press (the Dashboard's
// row menus). A mouse move comes first, as in click.swift.
let a = CommandLine.arguments
let p = CGPoint(x: Double(a[1])!, y: Double(a[2])!)
CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)!.post(tap: .cghidEventTap)
usleep(150000)
for t in [CGEventType.rightMouseDown, .rightMouseUp] {
  CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .right)!.post(tap: .cghidEventTap)
  usleep(50000)
}
