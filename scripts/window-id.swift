import CoreGraphics
import Foundation
// Prints the CGWindowID of the first on-screen window owned by <pid> (for screencapture -l), or
// nothing when it has none.
let pid = Int32(CommandLine.arguments[1])!
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list where (w[kCGWindowOwnerPID as String] as? Int32) == pid {
  if let b = w[kCGWindowBounds as String] as? [String: Double], (b["Height"] ?? 0) > 40 {
    print(w[kCGWindowNumber as String] as! Int)
    break
  }
}
