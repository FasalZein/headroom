// Prints the text Vision recognizes in a PNG, one line per observation (CI e2e helper; reads a
// file, touches no screen). Usage: ocr <png>
import Foundation
import Vision

let url = URL(fileURLWithPath: CommandLine.arguments[1])
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.usesLanguageCorrection = false
do {
    try VNImageRequestHandler(url: url).perform([request])
} catch {
    FileHandle.standardError.write("ocr: \(url.path): \(error)\n".data(using: .utf8)!)
    exit(1)
}
for o in request.results ?? [] {
    if let t = o.topCandidates(1).first { print(t.string) }
}
