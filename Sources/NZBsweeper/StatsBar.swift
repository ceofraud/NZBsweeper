import SwiftUI
import NZBsweeperEngine

/// The stats bar in the window's footer: time left, speed, size left and this month's traffic in fixed
/// slots about 100 points apart with solid symbols, then connections and SSL on the right.
struct StatsBar: View {
    @Environment(Engine.self) private var engine

    var body: some View {
        HStack(spacing: 4) {
            stat("clock", eta, help: "Download Time Remaining", width: 100)
            HStack(spacing: 6) {
                Image(systemName: "arrow.down").font(.system(size: 11, weight: .black))
                Text(speed).foregroundStyle(Color.primary.opacity(0.87))
                if engine.settings.effectiveSpeedLimit != nil { Image(systemName: "tortoise.fill").font(.system(size: 11)) }
            }
            .frame(width: 100, alignment: .leading)
            .help(speedHelp)
            stat("arrow.right.circle", engine.remainingBytes > 0 ? Format.bytes(engine.remainingBytes) : "-", help: "Remaining Queue Size", width: 100)
            stat("calendar", engine.transferredThisMonth > 0 ? Format.bytes(engine.transferredThisMonth) : "-",
                 help: "Transferred this month: \(Format.bytes(engine.transferredThisMonth))", width: 110)
            Spacer(minLength: 8)
            notice
            HStack(spacing: 4) {
                Image(systemName: "powerplug.portrait").font(.system(size: 11, weight: .semibold))
                Text("\(engine.activeConnections)/\(engine.totalConnections)")
            }
            .foregroundStyle(serverError == nil ? Color.primary : Color.orange)
            .help(connectionDetails)
            if engine.vpn.state != .off {
                vpnShield
            }
            if !usableServers.isEmpty {
                Image(systemName: usableServers.allSatisfy(\.useTLS) ? "lock.fill" : "lock.open.fill")
                    .font(.system(size: 11))
                    .help(usableServers.allSatisfy(\.useTLS) ? "All connections use SSL" : "Some connections are not encrypted")
            }
        }
        .font(.system(size: 12.5))
        .lineLimit(1)
        .frame(height: 18)
        // The stats start a little in from the edge.
        .padding(.leading, 19)
        .padding(.trailing, 10)
        .padding(.vertical, 2)
    }

    private func stat(_ systemImage: String, _ value: String, help: String, width: CGFloat) -> some View {
        HStack(spacing: 6) {
            Image(systemName: systemImage).font(.system(size: 11, weight: .bold))
            Text(value).foregroundStyle(Color.primary.opacity(0.87))
        }
        .frame(width: width, alignment: .leading)
        .help(help)
    }

    private var usableServers: [ServerConfig] { engine.settings.servers.filter { $0.enabled && !$0.host.isEmpty } }

    private var eta: String {
        guard engine.speed > 0, engine.remainingBytes > 0 else { return "-" }
        return Format.duration(Double(engine.remainingBytes) / Double(engine.speed))
    }

    private var speed: String {
        guard engine.speed > 0 else { return "-" }
        return Format.speed(engine.speed)
    }

    private var speedHelp: String {
        engine.settings.effectiveSpeedLimit.map { "Download speed, limited to \(Format.speed($0))" } ?? "Download speed"
    }

    /// Green with a check through a VPN, orange with "!" when not, red with a cross while downloads wait
    /// for it, an outline while not known.
    private var vpnShield: some View {
        let (symbol, color): (String, Color) = switch engine.vpn.state {
        case .protected: ("checkmark.shield.fill", .green)
        case .exposed: ("exclamationmark.shield.fill", .orange)
        case .blocked: ("xmark.shield.fill", .red)
        default: ("shield", .secondary)
        }
        return Image(systemName: symbol)
            .font(.system(size: 11))
            .foregroundStyle(color)
            .help(vpnDetails)
    }

    /// "VPN", what the check found, then where each server's connections go.
    private var vpnDetails: String {
        var text = "VPN\n\(engine.vpn.summary)"
        if !engine.vpn.details.isEmpty { text += "\n\n" + engine.vpn.details.joined(separator: "\n") }
        return text
    }

    /// "Connection details", then each server's active/maximum connections under Primary and Backup.
    private var connectionDetails: String {
        func section(_ title: String, _ servers: [ServerConfig]) -> String? {
            guard !servers.isEmpty else { return nil }
            let lines = servers.map { server -> String in
                let line = "\(server.displayName): \(engine.serverStatus[server.id]?.activeConnections ?? 0)/\(server.connections)"
                return engine.serverStatus[server.id]?.lastError.map { "\(line) – \($0)" } ?? line
            }
            return ([title] + lines).joined(separator: "\n")
        }
        let sections = [section("Primary", usableServers.filter { !$0.isBackup }), section("Backup", usableServers.filter(\.isBackup))]
        return (["Connection details"] + sections.compactMap { $0 }).joined(separator: "\n\n")
    }

    /// Engine errors, a scheduler window, or missing post-processing tools take the free space in the middle.
    @ViewBuilder private var notice: some View {
        let settings = engine.settings
        if let error = engine.lastError {
            HStack(spacing: 4) {
                Button { engine.clearError() } label: { Text("✖") }
                    .buttonStyle(.borderless)
                    .help("Dismiss")
                Text("⚠ \(error)").foregroundStyle(.orange).lineLimit(1).help(error)
            }
            .padding(.trailing, 8)
        } else if settings.schedulerPausesDownloads {
            Text("🕐 Paused by scheduler").foregroundStyle(.orange).padding(.trailing, 8)
        } else if engine.vpn.state == .blocked {
            Text("⚠ Kill switch: waiting for the VPN").foregroundStyle(.orange).lineLimit(1).help(engine.vpn.summary).padding(.trailing, 8)
        } else if settings.scheduler.enabled && settings.scheduler.action == .speedLimit && settings.scheduler.isActive(at: Date()) {
            Text("🕐 Limited by scheduler").foregroundStyle(.secondary).padding(.trailing, 8)
        } else if !engine.tools.missing.isEmpty {
            Text("⚠ Missing \(engine.tools.missing.joined(separator: ", "))")
                .foregroundStyle(.orange)
                .lineLimit(1)
                .help("Post-processing needs these tools: \(engine.tools.installHint)")
                .padding(.trailing, 8)
        }
    }

    private var serverError: String? {
        engine.settings.servers.compactMap { server in
            engine.serverStatus[server.id]?.lastError.map { "\(server.displayName): \($0)" }
        }.first
    }
}

/// Speed limit settings, a sheet from the ☰ menu as in the egui app: they apply right away. Fields follow
/// right-aligned labels, and the countdown sits beside Close.
struct SpeedLimitSheet: View {
    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    /// Minutes for "Automatic Disable After"; follows the settings when a disable time is set.
    @State private var minutes = 10

    var body: some View {
        @Bindable var engine = engine
        VStack(alignment: .leading, spacing: 0) {
            SheetHeader(title: "Speed Limit", subtitle: "Applies right away")
            Divider().padding(.horizontal, 20).padding(.bottom, 8)
            VStack(alignment: .leading, spacing: 10) {
                Toggle("Enable Speed Limit", isOn: $engine.settings.speedLimitEnabled)
                Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 8, verticalSpacing: 10) {
                    GridRow {
                        Text("Speed (KB/s):").frame(width: 110, alignment: .trailing)
                        HStack(spacing: 4) {
                            TextField("Speed", value: $engine.settings.speedLimitKB, format: .number.grouping(.never))
                                .labelsHidden().frame(width: 80)
                            Stepper("Speed", value: $engine.settings.speedLimitKB, in: 1...1_000_000, step: 10).labelsHidden()
                        }
                    }
                    GridRow {
                        Toggle("Automatic Disable After", isOn: autoDisable).gridCellColumns(2)
                    }
                    GridRow {
                        Text("Minutes:").frame(width: 110, alignment: .trailing)
                        HStack(spacing: 4) {
                            TextField("Minutes", value: minutesBinding, format: .number.grouping(.never)).labelsHidden().frame(width: 80)
                            Stepper("Minutes", value: minutesBinding, in: 1...1440).labelsHidden()
                        }
                        .disabled(engine.settings.speedLimitUntil == nil)
                    }
                }
                .disabled(!engine.settings.speedLimitEnabled)
                HStack {
                    if let until = engine.settings.speedLimitUntil, engine.settings.speedLimitEnabled {
                        TimelineView(.periodic(from: .now, by: 15)) { context in
                            Text("\(max(0, Int(until.timeIntervalSince(context.date) / 60))) minutes left").font(.caption)
                        }
                    }
                    Spacer()
                    Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
                }
                .padding(.top, 4)
            }
            .padding(.horizontal, 20)
            .padding(.bottom, 20)
        }
        .frame(width: 340)
        .background(Palette.row)
        .onAppear {
            if let until = engine.settings.speedLimitUntil { minutes = max(1, Int(until.timeIntervalSinceNow / 60)) }
        }
    }

    private var autoDisable: Binding<Bool> {
        Binding(
            get: { engine.settings.speedLimitUntil != nil },
            set: { on in engine.settings.speedLimitUntil = on ? Date().addingTimeInterval(Double(minutes) * 60) : nil })
    }

    /// Changing the minutes restarts the countdown from now.
    private var minutesBinding: Binding<Int> {
        Binding(
            get: { minutes },
            set: { value in
                minutes = max(1, value)
                if engine.settings.speedLimitUntil != nil {
                    engine.settings.speedLimitUntil = Date().addingTimeInterval(Double(minutes) * 60)
                }
            })
    }
}
