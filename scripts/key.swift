import CoreGraphics
import Foundation
// Posts one key press (virtual key code, e.g. 53 = Escape) to process <pid> only, so another app
// that holds the keyboard focus (a parallel e2e run's browser) does not take it.
// Usage: key <pid> <code> [shift]  (shift: held with the key, e.g. 48 shift = Shift+Tab)
let a = CommandLine.arguments
let pid = pid_t(a[1])!
let code = CGKeyCode(a[2])!
let shift = a.count > 3 && a[3] == "shift"
for down in [true, false] {
  let e = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)!
  if shift { e.flags = .maskShift }
  e.postToPid(pid)
  usleep(50000)
}
