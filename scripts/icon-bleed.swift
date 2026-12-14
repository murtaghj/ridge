// Make an icon picture edge to edge: macOS 26 puts an icon that brings its
// own shape inside a grey frame, and cuts one that fills its square to the
// system shape itself. Icon Composer draws the shape, so the corners and
// margin around it are filled here with the tile's own background, taken
// from the column down its middle.
//
// usage: swift icon-bleed.swift in.png out.png
import AppKit

let args = CommandLine.arguments
guard args.count == 3, let source = NSImage(contentsOfFile: args[1]),
      let image = source.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
    FileHandle.standardError.write("usage: icon-bleed.swift in.png out.png\n".data(using: .utf8)!)
    exit(1)
}
let (w, h) = (image.width, image.height)
let space = CGColorSpace(name: CGColorSpace.sRGB)!
let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
let all = CGRect(x: 0, y: 0, width: w, height: h)
// The middle column, without the rim at its top and bottom, stretched over
// the whole square.
let inset = max(1, Int(Double(h) * 0.06))
let column = image.cropping(to: CGRect(x: w / 2, y: inset, width: 1, height: h - 2 * inset))!
ctx.interpolationQuality = .high
ctx.draw(column, in: all)
ctx.draw(image, in: all)
let out = NSBitmapImageRep(cgImage: ctx.makeImage()!)
try! out.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: args[2]))
