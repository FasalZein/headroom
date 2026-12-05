import CoreGraphics
import Foundation
// Control-click at (x, y) in global points: opens a tray item's menu (Rune: secondary click).
let a = CommandLine.arguments
let p = CGPoint(x: Double(a[1])!, y: Double(a[2])!)
for t in [CGEventType.leftMouseDown, .leftMouseUp] {
  let e = CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)!
  e.flags = .maskControl
  e.post(tap: .cghidEventTap)
  usleep(50000)
}
