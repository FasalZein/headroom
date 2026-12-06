import CoreGraphics
import Foundation
// Prints "x y w h" (global points, top-left origin, as click.swift takes) of the first on-screen
// window owned by <pid> that is taller than 40 pt, or nothing when it has none.
let pid = Int32(CommandLine.arguments[1])!
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list where (w[kCGWindowOwnerPID as String] as? Int32) == pid {
  if let b = w[kCGWindowBounds as String] as? [String: Double], (b["Height"] ?? 0) > 40 {
    print(Int(b["X"]!), Int(b["Y"]!), Int(b["Width"]!), Int(b["Height"]!))
    break
  }
}
