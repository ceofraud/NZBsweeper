import SwiftUI
import UniformTypeIdentifiers
import NZBsweeperEngine

/// The colors the egui app uses for its bars and panels (theme.rs), light and dark.
enum Palette {
    /// A color that follows the window's appearance.
    static func dynamic(light: NSColor, dark: NSColor) -> Color {
        Color(nsColor: NSColor(name: nil) { $0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light })
    }

    static func gray(_ white: Int) -> NSColor { NSColor(srgbRed: CGFloat(white) / 255, green: CGFloat(white) / 255, blue: CGFloat(white) / 255, alpha: 1) }

    /// The bars' fill in the dark theme.
    static let darkBar = NSColor(srgbRed: 0x2C / 255, green: 0x2C / 255, blue: 0x2E / 255, alpha: 1)
    /// The hairlines between the bars and the content, darker in the light theme.
    static let hairline = dynamic(light: gray(0xB3), dark: NSColor.white.withAlphaComponent(0.12))
    /// The title bar: a light gradient from near white down to the filter bar's gray.
    static let titleBar = LinearGradient(colors: [dynamic(light: gray(0xFE), dark: darkBar), dynamic(light: gray(0xE3), dark: darkBar)],
                                         startPoint: .top, endPoint: .bottom)
    /// The filter bar, continuing the title bar.
    static let filterBar = dynamic(light: gray(0xE1), dark: darkBar)
    /// The stats bar in the footer.
    static let footer = dynamic(light: gray(0xE8), dark: darkBar)
    /// The info panel, a lighter gray than the bars.
    static let infoPanel = dynamic(light: gray(0xF0), dark: darkBar)

    static func rgb(_ hex: UInt32) -> NSColor {
        NSColor(srgbRed: CGFloat(hex >> 16 & 0xFF) / 255, green: CGFloat(hex >> 8 & 0xFF) / 255, blue: CGFloat(hex & 0xFF) / 255, alpha: 1)
    }

    /// White rows, sheets and lists (theme.rs `row`).
    static let row = dynamic(light: .white, dark: rgb(0x1E1E1E))
    /// A selected queue row is a gradient from `selectionTop` down to `selection`.
    static let selectionTop = dynamic(light: rgb(0x88ACE7), dark: rgb(0x4A7BC8))
    static let selection = dynamic(light: rgb(0x3876D7), dark: rgb(0x2A5CB0))
    /// Size and percentage on a selected queue row.
    static let selectionDetail = Color(nsColor: rgb(0xABE8FF))
    static let selectionPercent = Color(nsColor: rgb(0x9EDBFF))
    /// The row buttons' discs.
    static let buttonGray = dynamic(light: rgb(0x8E8E93), dark: rgb(0x98989D))
    /// The group dot of a download without a group: light gray.
    static let noGroup = rgb(0xDCDCDC)
}

/// The priority mark under a waiting download's buttons: a green triangle up for high, a red one
/// down for low, a gray line for normal.
struct PriorityMark: View {
    var priority: JobPriority

    var body: some View {
        Canvas { context, size in
            let r = CGRect(origin: .zero, size: size).insetBy(dx: 3, dy: 0.5)
            var path = Path()
            switch priority {
            case .high:
                path.move(to: CGPoint(x: r.minX, y: r.maxY)); path.addLine(to: CGPoint(x: r.midX, y: r.minY)); path.addLine(to: CGPoint(x: r.maxX, y: r.maxY))
                context.fill(path, with: .color(Color(nsColor: Palette.rgb(0x86C351))))
            case .low:
                path.move(to: CGPoint(x: r.minX, y: r.minY)); path.addLine(to: CGPoint(x: r.maxX, y: r.minY)); path.addLine(to: CGPoint(x: r.midX, y: r.maxY))
                context.fill(path, with: .color(Color(nsColor: Palette.rgb(0xEA3D03))))
            default:
                context.fill(Path(CGRect(x: r.minX, y: r.midY - 1, width: r.width, height: 2)), with: .color(Palette.buttonGray.opacity(0.8)))
            }
        }
        .frame(width: 20, height: 10)
        .help("\(priority.label) priority")
    }
}

/// A folder chooser as the egui app has it: the folder's icon and path left-aligned in a fixed width, so
/// the Choose… buttons line up, then "Choose…".
struct FolderRow: View {
    @Binding var url: URL
    /// The width of the path, so rows of choosers line up.
    var width: CGFloat = 260
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        HStack(spacing: 8) {
            HStack(spacing: 4) {
                Image(nsImage: NSWorkspace.shared.icon(for: .folder)).resizable().frame(width: 16, height: 16)
                    .opacity(enabled ? 1 : 0.45)
                Text(url.path(percentEncoded: false).replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                    .lineLimit(1).truncationMode(.middle)
                    .help(url.path(percentEncoded: false))
            }
            .frame(width: width, alignment: .leading)
            Button("Choose…", action: choose).fixedSize()
        }
        .fixedSize()
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.directoryURL = url
        if panel.runModal() == .OK, let chosen = panel.url { url = chosen }
    }
}

/// The folder with the settings and the queue: shown like a folder chooser, but it cannot be changed;
/// "Open Folder" opens it in Finder.
struct ConfigFolderRow: View {
    var url: URL
    var width: CGFloat = 260

    var body: some View {
        HStack(spacing: 8) {
            HStack(spacing: 4) {
                Image(nsImage: NSWorkspace.shared.icon(for: .folder)).resizable().frame(width: 16, height: 16)
                Text(url.path(percentEncoded: false).replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                    .lineLimit(1).truncationMode(.middle)
                    .help(url.path(percentEncoded: false))
            }
            .frame(width: width, alignment: .leading)
            Button("Open Folder") {
                try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
                NSWorkspace.shared.open(url)
            }
            .help("Where NZBsweeper keeps its settings and the queue")
            .fixedSize()
        }
        .fixedSize()
    }
}

/// A program chooser for the Tools box: the file in use ("Not found" in orange when there is none or
/// it is not a program), and "Choose…", which hands the new file to `choose`.
struct ToolRow: View {
    var url: URL?
    var installHint: String
    /// The width of the path, so it lines up with the folder choosers.
    var width: CGFloat = 260
    var choose: (URL) -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        let usable = url.map { FileManager.default.isExecutableFile(atPath: $0.path(percentEncoded: false)) } ?? false
        HStack(spacing: 8) {
            HStack(spacing: 4) {
                Image(nsImage: NSWorkspace.shared.icon(for: .unixExecutable)).resizable().frame(width: 16, height: 16)
                    .opacity(enabled ? 1 : 0.45)
                Text(url?.path(percentEncoded: false).replacingOccurrences(of: NSHomeDirectory(), with: "~") ?? "Not found")
                    .lineLimit(1).truncationMode(.middle)
                    .foregroundStyle(usable ? Color.primary : .orange)
                    .help(help(usable: usable))
            }
            .frame(width: width, alignment: .leading)
            Button("Choose…", action: pick).fixedSize()
        }
        .fixedSize()
    }

    private func help(usable: Bool) -> String {
        guard let url else { return "To install it: \(installHint)" }
        return usable ? url.path(percentEncoded: false) : "\(url.path(percentEncoded: false)) is not a program"
    }

    private func pick() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.treatsFilePackagesAsDirectories = true
        panel.directoryURL = url?.deletingLastPathComponent()
        if panel.runModal() == .OK, let chosen = panel.url { choose(chosen) }
    }
}

/// The thick, rounded progress bar of the queue rows: wide, slanted bands only a shade
/// darker than the bar, kept off the rounded ends, and an edge in a darker tone of the bar's color.
struct StripedProgressBar: View {
    var value: Double
    var color: NSColor

    var body: some View {
        GeometryReader { geo in
            let fraction = min(max(value, 0), 1)
            let height = geo.size.height
            let width = max(geo.size.width * fraction, height)
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(Color.primary.opacity(0.07))
                    .overlay(Capsule().strokeBorder(Color.primary.opacity(0.18), lineWidth: 0.5))
                if fraction > 0 {
                    Capsule()
                        .fill(Color(nsColor: color))
                        .overlay {
                            Stripes(period: 22, band: 11, slant: height * 0.7)
                                .fill(Color.black.opacity(9 / 255))
                                .padding(.horizontal, height / 2)
                        }
                        .overlay(Capsule().strokeBorder(Color(nsColor: color.darkened(0.72)), lineWidth: 1))
                        .frame(width: width)
                }
            }
        }
        .frame(height: 13)
        .accessibilityRepresentation { ProgressView(value: value) }
    }
}

/// Slanted bands: `band` wide every `period` points, leaning `slant` points over the height.
private struct Stripes: Shape {
    var period: CGFloat
    var band: CGFloat
    var slant: CGFloat

    func path(in rect: CGRect) -> Path {
        var path = Path()
        var x = -slant
        while x < rect.width {
            path.move(to: CGPoint(x: x, y: rect.maxY))
            path.addLine(to: CGPoint(x: x + slant, y: rect.minY))
            path.addLine(to: CGPoint(x: x + slant + band, y: rect.minY))
            path.addLine(to: CGPoint(x: x + band, y: rect.maxY))
            path.closeSubpath()
            x += period
        }
        return path.intersection(Path(rect))
    }
}

/// The group marker in front of each title: a glossy ball, lighter at the top, with a dark rim.
struct GroupDot: View {
    var color: NSColor

    var body: some View {
        Circle()
            .fill(LinearGradient(colors: [Color(nsColor: color.blended(withFraction: 0.35, of: .white) ?? color),
                                          Color(nsColor: color.darkened(0.95))],
                                 startPoint: .top, endPoint: .bottom))
            .overlay(Circle().strokeBorder(Color(nsColor: color.darkened(0.45)), lineWidth: 1))
            .frame(width: 13, height: 13)
    }
}

extension NSColor {
    /// This color with its red, green and blue scaled by `factor`.
    func darkened(_ factor: CGFloat) -> NSColor {
        guard let rgb = usingColorSpace(.sRGB) else { return self }
        return NSColor(srgbRed: rgb.redComponent * factor, green: rgb.greenComponent * factor, blue: rgb.blueComponent * factor, alpha: rgb.alphaComponent)
    }
}

/// White glyph on a gray disc, the row action style: 18 points, darker while hovered.
struct CircleButton: View {
    var systemImage: String
    var help: String
    var tint: Color = Palette.buttonGray
    var action: (() -> Void)?
    @State private var hovered = false

    var body: some View {
        let disc = Image(systemName: systemImage)
            .font(.system(size: 9, weight: .heavy))
            .foregroundStyle(.white)
            .frame(width: 18, height: 18)
            .background(Circle().fill(tint.opacity(action != nil && hovered ? 0.85 : 0.7)))
            .onHover { hovered = $0 }
            .help(help)
        if let action {
            Button(action: action) { disc }
                .buttonStyle(.plain)
                .accessibilityLabel(help)
        } else {
            disc.accessibilityLabel(help)
        }
    }
}

/// Group colors: the one set in the group's configuration, else a fixed palette entry picked by a
/// stable hash of the name, so a group keeps its color across launches. No group is light gray.
enum GroupColor {
    private static let palette: [NSColor] = [.systemBlue, .systemRed, .systemGreen, .systemOrange, .systemPurple,
                                             .systemTeal, .systemPink, .systemYellow, .systemIndigo, .systemBrown]

    static func nsColor(for category: String?, in settings: EngineSettings) -> NSColor {
        guard let category else { return Palette.noGroup }
        let group = settings.group(named: category)
        if let hex = group?.color, let color = NSColor(hex: hex) { return color }
        return paletteColor(for: group?.name ?? category)
    }

    static func paletteColor(for name: String) -> NSColor {
        var hash: UInt64 = 5381 // djb2; String.hashValue changes every launch
        for byte in name.lowercased().utf8 { hash = hash &* 33 &+ UInt64(byte) }
        return palette[Int(hash % UInt64(palette.count))]
    }

    static func color(for category: String?, in settings: EngineSettings) -> Color {
        Color(nsColor: nsColor(for: category, in: settings))
    }

    /// A colored pill for menu items, which drop the color of SF Symbols.
    static func swatch(for category: String?, in settings: EngineSettings, all: Bool = false) -> NSImage {
        swatch(all ? .white : nsColor(for: category, in: settings))
    }

    static func swatch(_ color: NSColor) -> NSImage {
        let image = NSImage(size: NSSize(width: 22, height: 12), flipped: false) { rect in
            let pill = NSBezierPath(roundedRect: rect.insetBy(dx: 0.5, dy: 0.5), xRadius: 5.5, yRadius: 5.5)
            color.setFill()
            pill.fill()
            NSColor.black.withAlphaComponent(0.3).setStroke()
            pill.stroke()
            return true
        }
        image.isTemplate = false
        return image
    }
}

extension NSColor {
    /// `#RRGGBB`
    convenience init?(hex: String) {
        let digits = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
        guard digits.count == 6, let value = UInt32(digits, radix: 16) else { return nil }
        self.init(srgbRed: CGFloat(value >> 16 & 0xFF) / 255, green: CGFloat(value >> 8 & 0xFF) / 255,
                  blue: CGFloat(value & 0xFF) / 255, alpha: 1)
    }

    var hexString: String? {
        guard let rgb = usingColorSpace(.sRGB) else { return nil }
        let channels = [rgb.redComponent, rgb.greenComponent, rgb.blueComponent].map { Int(($0 * 255).rounded()) }
        return String(format: "#%02X%02X%02X", channels[0], channels[1], channels[2])
    }
}

enum FileIcon {
    /// The Finder icon for files with this name's extension.
    @MainActor static func image(forFileName name: String) -> NSImage {
        let type = UTType(filenameExtension: (name as NSString).pathExtension) ?? .data
        return NSWorkspace.shared.icon(for: type)
    }
}

/// The egui app's placeholder for an empty selection: a 16-point title and a hint under it.
struct NothingSelected: View {
    var title: String
    var hint: String

    var body: some View {
        VStack(spacing: 4) {
            Text(title).font(.system(size: 16))
            Text(hint).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }
        .padding(.top, 100)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    }
}

/// A titled, lightly filled box, as the preference panes group their options.
struct PreferenceBox<Content: View>: View {
    var title: String?
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let title {
                Text(title).font(.callout).padding(.leading, 6)
            }
            VStack(alignment: .leading, spacing: 8) { content }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 6).fill(Color.primary.opacity(0.04)))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Color.primary.opacity(0.08)))
        }
    }
}

/// The room between buttons side by side: the row buttons, + and −. The egui app's `BUTTON_GAP`.
let buttonGap: CGFloat = 5

/// Square + and − buttons under a list, `buttonGap` apart.
struct AddRemoveButtons: View {
    var add: () -> Void
    var remove: () -> Void
    var canRemove: Bool

    var body: some View {
        HStack(spacing: buttonGap) {
            square(Button(action: add) { Image(systemName: "plus").frame(width: 22, height: 20) })
                .accessibilityLabel("Add")
            square(Button(action: remove) { Image(systemName: "minus").frame(width: 22, height: 20) })
                .disabled(!canRemove)
                .accessibilityLabel("Remove")
        }
    }

    private func square(_ button: some View) -> some View {
        button
            .buttonStyle(.borderless)
            .background(RoundedRectangle(cornerRadius: 4).strokeBorder(Color.primary.opacity(0.2)))
    }
}
