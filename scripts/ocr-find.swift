// Finds text in a window screenshot with Vision (CI e2e helper; reads a file, touches no screen).
// Prints the centre of the first (topmost) observation containing <text>, in window points:
// "<x> <y>" (pixels divided by E2E_SCALE, default 1). Exit 1 when no observation contains it.
//   ocr-find <png> <text> [min-y-points]
import Foundation
import Vision

let args = CommandLine.arguments
let url = URL(fileURLWithPath: args[1])
let needle = args[2]
let minY = args.count > 3 ? Double(args[3]) ?? 0 : 0
let scale = Double(ProcessInfo.processInfo.environment["E2E_SCALE"] ?? "1") ?? 1
guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
      let img = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
    FileHandle.standardError.write("ocr-find: cannot read \(url.path)\n".data(using: .utf8)!)
    exit(2)
}
let (w, h) = (Double(img.width), Double(img.height))
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.usesLanguageCorrection = false
try VNImageRequestHandler(cgImage: img).perform([request])
var hits: [(Double, Double)] = []
for o in request.results ?? [] {
    guard let t = o.topCandidates(1).first, t.string.contains(needle) else { continue }
    let b = o.boundingBox  // normalized, origin bottom-left
    let x = (b.midX * w) / scale
    let y = ((1 - b.midY) * h) / scale
    if y >= minY { hits.append((x, y)) }
}
guard let first = hits.min(by: { $0.1 < $1.1 }) else { exit(1) }
print("\(Int(first.0.rounded())) \(Int(first.1.rounded()))")
