import AppKit
import Foundation

/// Compile together with ThemeID, ThemePalette, DesignTokens and ApplicationIcon.
/// Uses the actual UI palettes and renderer; no duplicated theme RGB constants.
@main
struct IconAssetExporter {
    @MainActor static func main() throws {
        let root = URL(fileURLWithPath: CommandLine.arguments.dropFirst().first ?? FileManager.default.currentDirectoryPath)
        let resources = root.appendingPathComponent("AbacusApp/Resources", isDirectory: true)
        let evidence = root.appendingPathComponent("docs/theme-icon-verification", isDirectory: true)
        let temporary = FileManager.default.temporaryDirectory.appendingPathComponent("abacus-icons-\(UUID().uuidString)", isDirectory: true)
        let iconset = temporary.appendingPathComponent("AppIcon.iconset", isDirectory: true)
        for directory in [resources, evidence, iconset] {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        }
        defer { try? FileManager.default.removeItem(at: temporary) }
        let aqua = NSAppearance(named: .aqua)
        for theme in ThemeID.allCases {
            let bitmap = try require(ApplicationIcon.bitmap(for: theme, systemAppearance: aqua))
            try require(bitmap.representation(using: .png, properties: [:]))
                .write(to: evidence.appendingPathComponent("icon-\(theme.rawValue).png"))
        }
        for (name, size) in [
            ("icon_16x16", 16), ("icon_16x16@2x", 32), ("icon_32x32", 32), ("icon_32x32@2x", 64),
            ("icon_128x128", 128), ("icon_128x128@2x", 256), ("icon_256x256", 256),
            ("icon_256x256@2x", 512), ("icon_512x512", 512), ("icon_512x512@2x", 1024)
        ] {
            let bitmap = try require(ApplicationIcon.bitmap(for: .systemNative, pixelSize: size, systemAppearance: aqua))
            try require(bitmap.representation(using: .png, properties: [:]))
                .write(to: iconset.appendingPathComponent("\(name).png"))
        }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
        process.arguments = ["--convert", "icns", "--output", resources.appendingPathComponent("AppIcon.icns").path, iconset.path]
        try process.run(); process.waitUntilExit()
        guard process.terminationStatus == 0 else { throw ExportError.renderFailed }

        let preview = try require(CGContext(data: nil, width: 1200, height: 500, bitsPerComponent: 8, bytesPerRow: 0,
                                            space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        preview.setFillColor(NSColor(srgbRed: 0.95, green: 0.95, blue: 0.96, alpha: 1).cgColor)
        preview.fill(CGRect(x: 0, y: 0, width: 1200, height: 500))
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: preview, flipped: false)
        for (index, theme) in ThemeID.allCases.enumerated() {
            let bitmap = try require(ApplicationIcon.bitmap(for: theme, systemAppearance: aqua))
            let x = CGFloat(30 + index * 390)
            preview.draw(try require(bitmap.cgImage), in: CGRect(x: x, y: 115, width: 360, height: 360))
            let label = NSAttributedString(string: theme.displayName, attributes: [
                .font: NSFont.systemFont(ofSize: 24, weight: .medium), .foregroundColor: NSColor.darkGray
            ])
            label.draw(at: CGPoint(x: x + (360 - label.size().width) / 2, y: 65))
        }
        NSGraphicsContext.restoreGraphicsState()
        let bitmap = NSBitmapImageRep(cgImage: try require(preview.makeImage()))
        try require(bitmap.representation(using: .png, properties: [:]))
            .write(to: evidence.appendingPathComponent("icons-preview.png"))
        print("Exported AppIcon.icns, three theme PNGs and icons-preview.png.")
    }

    enum ExportError: Error { case renderFailed }
    static func require<T>(_ value: T?) throws -> T {
        guard let value else { throw ExportError.renderFailed }
        return value
    }
}
