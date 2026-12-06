import CoreGraphics
import Foundation
// A left-button drag from (x1, y1) to (x2, y2) in global points, in 10 steps (row reorder checks).
let a = CommandLine.arguments.dropFirst().map { Double($0)! }
let (from, to) = (CGPoint(x: a[0], y: a[1]), CGPoint(x: a[2], y: a[3]))
func post(_ t: CGEventType, _ p: CGPoint) {
  CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)!.post(tap: .cghidEventTap)
  usleep(60000)
}
post(.leftMouseDown, from)
for i in 1...10 {
  let f = Double(i) / 10
  post(.leftMouseDragged, CGPoint(x: from.x + (to.x - from.x) * f, y: from.y + (to.y - from.y) * f))
}
post(.leftMouseUp, to)
