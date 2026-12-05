// Placeholder app icon (a ring on a rounded square) until Design direction delivers the icon.
// Usage: swift scripts/icon.swift <out.png>   (writes a 1024x1024 PNG)
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let size = 1024
guard CommandLine.arguments.count == 2 else {
    FileHandle.standardError.write("usage: swift scripts/icon.swift <out.png>\n".data(using: .utf8)!)
    exit(2)
}
let ctx = CGContext(
    data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
    space: CGColorSpace(name: CGColorSpace.sRGB)!,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
let s = CGFloat(size)
let tile = CGRect(x: s * 0.1, y: s * 0.1, width: s * 0.8, height: s * 0.8)
ctx.addPath(CGPath(roundedRect: tile, cornerWidth: s * 0.18, cornerHeight: s * 0.18, transform: nil))
ctx.setFillColor(CGColor(srgbRed: 0.11, green: 0.13, blue: 0.17, alpha: 1))
ctx.fillPath()
ctx.setStrokeColor(CGColor(srgbRed: 0.36, green: 0.82, blue: 0.62, alpha: 1))
ctx.setLineWidth(s * 0.07)
ctx.strokeEllipse(in: tile.insetBy(dx: s * 0.17, dy: s * 0.17))
let url = URL(fileURLWithPath: CommandLine.arguments[1])
let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(dest, ctx.makeImage()!, nil)
guard CGImageDestinationFinalize(dest) else {
    FileHandle.standardError.write("icon.swift: could not write \(url.path)\n".data(using: .utf8)!)
    exit(1)
}
