import CoreGraphics
import Foundation
// Posts ⌘⇧<key> (virtual key code, e.g. 32 = U) to the HID event stream, as a keyboard would:
// a global shortcut must fire whichever app is frontmost. CI only (scripts/e2e-hotkey-macos.sh).
let code = CGKeyCode(CommandLine.arguments[1])!
let src = CGEventSource(stateID: .hidSystemState)
for down in [true, false] {
  let e = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: down)!
  e.flags = [.maskCommand, .maskShift]
  e.post(tap: .cghidEventTap)
  usleep(80000)
}
