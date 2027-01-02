import AppKit
import SwiftUI

// Draws LensFlash's icon and writes every size the asset catalog wants: the macOS rounded
// square, near black, with the face at rest on it: two white rounded eyes, level and alike.
//
//   xcrun swift Tests/make-icon.swift Assets.xcassets/AppIcon.appiconset
//
// With `--ios` and the iPhone app's folder it writes that app's one picture instead: the same
// plate and eyes filling the whole square, which iOS rounds itself.
//
//   xcrun swift Tests/make-icon.swift --ios iOS/Assets.xcassets/AppIcon.appiconset
//
// Each size is drawn for itself rather than scaled down from the largest, so the small ones
// get larger eyes and stay sharp.

/// One rendition, `pixels` on a side.
func icon(pixels: Int, fullBleed: Bool = false) -> Data {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels, bitsPerSample: 8, samplesPerPixel: 4,
                                  hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 32)!
    bitmap.size = NSSize(width: pixels, height: pixels)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    let context = NSGraphicsContext.current!.cgContext
    // Everything below is laid out on the 1024 canvas of Apple's template.
    let scale = CGFloat(pixels) / 1024
    context.scaleBy(x: scale, y: scale)
    if fullBleed {
        // The plate alone, grown to fill the square, with no corners, shadow or edge of its own.
        context.setFillColor(CGColor(gray: 0.035, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 1024, height: 1024))
        context.translateBy(x: 512, y: 512)
        context.scaleBy(x: 1024 / 824, y: 1024 / 824)
        context.translateBy(x: -512, y: -512)
    }

    // The plate: 824 on a side, 100 in from each edge, corners of 185.4 drawn as a continuous curve.
    let plate = CGRect(x: 100, y: 100, width: 824, height: 824)
    let squircle = fullBleed ? CGPath(rect: plate, transform: nil) : RoundedRectangle(cornerRadius: 185.4, style: .continuous).path(in: plate).cgPath

    // The soft shadow under the plate, as the template has it.
    context.saveGState()
    context.setShadow(offset: CGSize(width: 0, height: -10 * scale), blur: 21 * scale, color: CGColor(gray: 0, alpha: 0.3))
    context.addPath(squircle)
    context.setFillColor(CGColor(gray: 0.06, alpha: 1))
    context.fillPath()
    context.restoreGState()

    // Near black, a touch lighter toward the top so the plate reads as a surface.
    context.saveGState()
    context.addPath(squircle)
    context.clip()
    let shades = [CGColor(gray: 0.115, alpha: 1), CGColor(gray: 0.035, alpha: 1)] as CFArray
    let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceGray(), colors: shades, locations: [0, 1])!
    context.drawLinearGradient(gradient, start: CGPoint(x: 512, y: 924), end: CGPoint(x: 512, y: 100), options: [])
    context.restoreGState()

    // A hairline of light along the edge; too fine to matter on the small sizes.
    if pixels >= 128, !fullBleed {
        context.addPath(squircle)
        context.setStrokeColor(CGColor(gray: 1, alpha: 0.10))
        context.setLineWidth(3)
        context.strokePath()
    }

    // The eyes. On the watch they are a little taller than wide and sit either side of the
    // middle; the small sizes get larger ones, on whole pixels.
    let small = pixels <= 64
    var width: CGFloat = small ? 190 : 160
    var height: CGFloat = small ? 250 : 206
    var apart: CGFloat = 300      // between the eyes' centres
    var bottom: CGFloat = 512 - height / 2
    if small {
        // Whole pixels at this size: edges that fall between pixels turn grey.
        let pixel = 1024 / CGFloat(pixels)
        func whole(_ value: CGFloat) -> CGFloat { (value / pixel).rounded() * pixel }
        width = max(whole(width), 2 * pixel)
        height = max(whole(height), 3 * pixel)
        // An even gap between the eyes keeps them the same distance from the middle.
        let gap = max(whole(apart - width), 2 * pixel)
        apart = gap + width
        bottom = whole(512 - height / 2)
    }
    context.setFillColor(CGColor(gray: 1, alpha: 1))
    for side in [-1.0, 1.0] as [CGFloat] {
        let eye = CGRect(x: 512 + side * apart / 2 - width / 2, y: bottom, width: width, height: height)
        let radius = min(width, height) * (small ? 0.36 : 0.46)
        context.addPath(CGPath(roundedRect: eye, cornerWidth: radius, cornerHeight: radius, transform: nil))
    }
    context.fillPath()

    NSGraphicsContext.restoreGraphicsState()
    return bitmap.representation(using: .png, properties: [:])!
}

if let flag = CommandLine.arguments.firstIndex(of: "--ios") {
    let folder = URL(fileURLWithPath: CommandLine.arguments.count > flag + 1 ? CommandLine.arguments[flag + 1] : "iOS/Assets.xcassets/AppIcon.appiconset")
    try icon(pixels: 1024, fullBleed: true).write(to: folder.appendingPathComponent("icon_1024.png"))
    print("icon_1024.png: 1024 px")
    exit(0)
}

let folder = URL(fileURLWithPath: CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "Assets.xcassets/AppIcon.appiconset")
for (name, pixels) in [("icon_16x16", 16), ("icon_16x16@2x", 32), ("icon_32x32", 32), ("icon_32x32@2x", 64), ("icon_128x128", 128),
                       ("icon_128x128@2x", 256), ("icon_256x256", 256), ("icon_256x256@2x", 512), ("icon_512x512", 512), ("icon_512x512@2x", 1024)] {
    try icon(pixels: pixels).write(to: folder.appendingPathComponent(name + ".png"))
    print("\(name).png: \(pixels) px")
}
