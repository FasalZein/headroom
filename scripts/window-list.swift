import CoreGraphics
import Foundation
// Prints "<id> <x> <y> <width> <height>" for every on-screen window owned by <pid> (taller than
// 40 pt), one per line, front to back: pick the Settings window or the Dashboard by size.
let pid = Int32(CommandLine.arguments[1])!
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list where (w[kCGWindowOwnerPID as String] as? Int32) == pid {
  if let b = w[kCGWindowBounds as String] as? [String: Double], (b["Height"] ?? 0) > 40 {
    let id = w[kCGWindowNumber as String] as! Int
    print("\(id) \(Int(b["X"] ?? 0)) \(Int(b["Y"] ?? 0)) \(Int(b["Width"] ?? 0)) \(Int(b["Height"] ?? 0))")
  }
}
