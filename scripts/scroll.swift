import CoreGraphics
import Foundation
// Moves the pointer to (x, y) in global points and scrolls the view under it by dy pixels
// (negative: down). Used where a scroll view's content runs past the window (the Dashboard drawer).
let a = CommandLine.arguments
let p = CGPoint(x: Double(a[1])!, y: Double(a[2])!)
CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)!.post(tap: .cghidEventTap)
usleep(100000)
let e = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: Int32(a[3])!, wheel2: 0, wheel3: 0)!
e.location = p
e.post(tap: .cghidEventTap)
usleep(300000)
