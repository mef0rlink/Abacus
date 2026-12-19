import AppKit
import SwiftUI

/// The selected interlocking-square mark, rendered from one vector outline.
/// Colors come from the same palette as the UI. No ledger state is involved.
@MainActor
public enum ApplicationIcon {
    /// Updates the running application's Dock icon. The signed bundle's Finder
    /// icon remains the packaged systemNative artwork.
    public static func apply(_ theme: ThemeID) {
        guard let app = NSApp, let image = image(for: theme) else { return }
        app.applicationIconImage = image
    }

    public static func image(for theme: ThemeID, systemAppearance: NSAppearance? = nil) -> NSImage? {
        guard let bitmap = bitmap(for: theme, systemAppearance: systemAppearance) else { return nil }
        let image = NSImage(size: NSSize(width: 512, height: 512))
        bitmap.size = image.size
        image.addRepresentation(bitmap)
        return image
    }

    /// Also used by the asset exporter so the packaged icon and running icon
    /// have identical geometry. The transparent border is drawn directly, not
    /// removed from a generated comparison image.
    public static func bitmap(
        for theme: ThemeID,
        pixelSize: Int = 1024,
        systemAppearance: NSAppearance? = nil
    ) -> NSBitmapImageRep? {
        guard (16...1024).contains(pixelSize),
              let colorSpace = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(
                data: nil, width: pixelSize, height: pixelSize, bitsPerComponent: 8,
                bytesPerRow: 0, space: colorSpace,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
              ) else { return nil }

        let appearance: NSAppearance?
        switch theme {
        case .systemNative: appearance = systemAppearance ?? NSApp?.effectiveAppearance ?? NSAppearance(named: .aqua)
        case .warmLedger: appearance = NSAppearance(named: .aqua)
        case .darkData: appearance = NSAppearance(named: .darkAqua)
        }
        guard let appearance else { return nil }
        context.scaleBy(x: CGFloat(pixelSize) / 1024, y: CGFloat(pixelSize) / 1024)
        appearance.performAsCurrentDrawingAppearance {
            draw(in: context, palette: ThemeRegistry.palette(for: theme))
        }
        guard let image = context.makeImage() else { return nil }
        return NSBitmapImageRep(cgImage: image)
    }

    private static func draw(in context: CGContext, palette: ThemePalette) {
        let tile = CGPath(
            roundedRect: CGRect(x: 100, y: 100, width: 824, height: 824),
            cornerWidth: 184, cornerHeight: 184, transform: nil
        )
        let background = color(palette.background)
        let surface = color(palette.elevatedSurface)
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -9), blur: 15,
                          color: NSColor.black.withAlphaComponent(palette.isDark ? 0.24 : 0.12).cgColor)
        context.addPath(tile)
        context.setFillColor(background.cgColor)
        context.fillPath()
        context.restoreGState()
        gradient(in: context, path: tile, bottom: background, top: surface,
                 from: CGPoint(x: 512, y: 100), to: CGPoint(x: 512, y: 924))

        let upperTone: Color
        switch palette.id {
        case .systemNative: upperTone = palette.chartSeries.last ?? palette.accent
        case .warmLedger: upperTone = palette.chartSeries.first ?? palette.accent
        case .darkData: upperTone = palette.primaryText
        }
        let upperColor = color(upperTone)
        let lowerColor = color(palette.accent)
        let upper = CGRect(x: 236, y: 360, width: 408, height: 408)
        let lower = CGRect(x: 402, y: 196, width: 408, height: 408)
        band(in: context, rect: lower, color: lowerColor)
        band(in: context, rect: upper, color: upperColor)

        // The lower loop passes in front at the lower-left crossing; the upper
        // loop passes in front at the upper-right crossing. Clipping only this
        // straight segment preserves one continuous gradient on each band.
        context.saveGState()
        context.clip(to: CGRect(x: 398, y: 284, width: 84, height: 200))
        band(in: context, rect: lower, color: lowerColor)
        context.restoreGState()
    }

    private static func band(in context: CGContext, rect: CGRect, color: NSColor) {
        let path = CGMutablePath()
        path.addRoundedRect(in: rect, cornerWidth: 126, cornerHeight: 126)
        path.addRoundedRect(in: rect.insetBy(dx: 74, dy: 74), cornerWidth: 52, cornerHeight: 52)

        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -4), blur: 7,
                          color: NSColor.black.withAlphaComponent(0.18).cgColor)
        context.addPath(path)
        context.setFillColor(color.cgColor)
        context.fillPath(using: .evenOdd)
        context.restoreGState()
        gradient(in: context, path: path, bottom: blend(color, with: .black, fraction: 0.06),
                 top: blend(color, with: .white, fraction: 0.09),
                 from: CGPoint(x: rect.midX, y: rect.minY), to: CGPoint(x: rect.midX, y: rect.maxY))
    }

    private static func gradient(
        in context: CGContext, path: CGPath, bottom: NSColor, top: NSColor,
        from: CGPoint, to: CGPoint
    ) {
        guard let gradient = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
                                        colors: [bottom.cgColor, top.cgColor] as CFArray,
                                        locations: [0, 1]) else { return }
        context.saveGState()
        context.addPath(path)
        context.clip(using: .evenOdd)
        context.drawLinearGradient(gradient, start: from, end: to, options: [])
        context.restoreGState()
    }

    private static func color(_ value: Color) -> NSColor {
        NSColor(value).usingColorSpace(.sRGB) ?? .black
    }

    private static func blend(_ value: NSColor, with other: NSColor, fraction: CGFloat) -> NSColor {
        let other = other.usingColorSpace(.sRGB) ?? .black
        return NSColor(srgbRed: value.redComponent * (1 - fraction) + other.redComponent * fraction,
                       green: value.greenComponent * (1 - fraction) + other.greenComponent * fraction,
                       blue: value.blueComponent * (1 - fraction) + other.blueComponent * fraction, alpha: 1)
    }
}
