import CoreGraphics
import Foundation
// Prints the CGWindowID of the first on-screen window owned by <pid> (for screencapture -l), or
// nothing when it has none. With --origin, prints "<id> <x> <y>": the window's top-left corner in
// global points as well (clicks inside the popup without asking System Events, which takes focus).
let pid = Int32(CommandLine.arguments[1])!
let origin = CommandLine.arguments.dropFirst(2).contains("--origin")
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list where (w[kCGWindowOwnerPID as String] as? Int32) == pid {
  if let b = w[kCGWindowBounds as String] as? [String: Double], (b["Height"] ?? 0) > 40 {
    let id = w[kCGWindowNumber as String] as! Int
    print(origin ? "\(id) \(Int(b["X"] ?? 0)) \(Int(b["Y"] ?? 0))" : "\(id)")
    break
  }
}
