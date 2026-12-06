import CoreGraphics
import Foundation
// A plain left click at (x, y) in global points (the outside-click close check).
// A mouse move comes first: a UI that hit-tests by the last hover position needs it. On the CI runner
// the cursor starts elsewhere, and a down/up alone only highlighted a menu item (e2e-uifix, run 47640012559).
let a = CommandLine.arguments
let p = CGPoint(x: Double(a[1])!, y: Double(a[2])!)
CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)!.post(tap: .cghidEventTap)
usleep(150000)
for t in [CGEventType.leftMouseDown, .leftMouseUp] {
  CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)!.post(tap: .cghidEventTap)
  usleep(50000)
}
