import CoreGraphics
import Foundation
// Posts one key press (virtual key code, e.g. 53 = Escape) to process <pid> only, so another app
// that holds the keyboard focus (a parallel e2e run's browser) does not take it.
let a = CommandLine.arguments
let pid = pid_t(a[1])!
let code = CGKeyCode(a[2])!
for down in [true, false] {
  CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)!.postToPid(pid)
  usleep(50000)
}
