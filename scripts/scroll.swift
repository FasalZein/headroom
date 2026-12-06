import CoreGraphics
import Foundation
// Moves the pointer to (x, y) in global points and scrolls the view under it by n wheel notches
// (line units; negative: down), one event per notch. Used where a scroll view's content runs past
// the window (the Dashboard drawer). Line units: Rune treats macOS line deltas as wheel notches.
let a = CommandLine.arguments
let p = CGPoint(x: Double(a[1])!, y: Double(a[2])!)
let n = Int32(a[3])!
CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)!.post(tap: .cghidEventTap)
usleep(150000)
for _ in 0..<abs(n) {
  let e = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: n < 0 ? -1 : 1, wheel2: 0, wheel3: 0)!
  e.location = p
  e.post(tap: .cghidEventTap)
  usleep(40000)
}
usleep(300000)
