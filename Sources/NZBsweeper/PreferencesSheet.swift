import SwiftUI
import NZBsweeperEngine

/// Preferences as a sheet on the main window: segmented panes edit a draft of the settings,
/// which Save applies at once and Cancel throws away.
struct PreferencesSheet: View {
    enum Pane: String, CaseIterable, Identifiable {
        case servers = "Servers", locations = "Locations", cleanup = "Cleanup", remote = "Remote", vpn = "VPN", view = "View", advanced = "Advanced"
        var id: Self { self }
    }

    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    @State private var draft: EngineSettings
    /// Passwords of the servers shown so far, keyed by server; written to the credential store on Save.
    @State private var passwords: [UUID: String] = [:]
    @State private var pane: Pane = .servers
    /// The app's own setting, kept in the user defaults rather than the engine's settings.
    @State private var appearance = Appearance.stored

    init(settings: EngineSettings, pane: Pane = .servers) {
        _draft = State(initialValue: settings)
        _pane = State(initialValue: pane)
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetHeader(title: "Settings", subtitle: "Change the way the application is configured")
            Divider().padding(.horizontal, 20)

            content
                .padding(.horizontal, 16)
                .padding(.top, 30)
                .padding(.bottom, 14)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .background(RoundedRectangle(cornerRadius: 8).fill(Color.primary.opacity(0.035)))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color.primary.opacity(0.08)))
                .overlay(alignment: .top) {
                    Picker("Pane", selection: $pane) {
                        ForEach(Pane.allCases) { Text($0.rawValue).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                    // The control is translucent: the sheet's color under it keeps the box's top edge from
                    // showing through the tabs.
                    .background(Capsule().fill(Palette.row))
                    .offset(y: -11)
                }
                .padding(.horizontal, 16)
                .padding(.top, 24)

            SheetButtons(cancel: { dismiss() }, confirm: save)
                .padding(16)
        }
        .frame(width: 680, height: 560)
        .background(Palette.row)
    }

    @ViewBuilder private var content: some View {
        switch pane {
        case .servers: ServersPane(servers: $draft.servers, passwords: $passwords)
        case .locations: LocationsPane(settings: $draft)
        case .cleanup: CleanupPane(settings: $draft)
        case .remote: RemotePane(settings: $draft)
        case .vpn: VPNPane(settings: $draft)
        case .view: ViewPane(appearance: $appearance)
        case .advanced: AdvancedPane(settings: $draft)
        }
    }

    private func save() {
        let kept = Set(draft.servers.map(\.id))
        for server in engine.settings.servers where !kept.contains(server.id) {
            engine.storePassword("", for: server.id)
        }
        let changedPasswords = passwords.filter { kept.contains($0.key) && $0.value != engine.password(for: $0.key) }
        // The draft is a copy from when the sheet opened. Settings it does not edit may have changed
        // since (the speed limit timer ran out, the remote API set a limit); keep their current values.
        var settings = draft
        let current = engine.settings
        settings.groups = current.groups
        settings.speedLimitEnabled = current.speedLimitEnabled
        settings.speedLimitKB = current.speedLimitKB
        settings.speedLimitUntil = current.speedLimitUntil
        settings.scheduler = current.scheduler
        settings.socketTimeout = current.socketTimeout
        engine.settings = settings
        // Storing a password reconnects that server with it.
        for (id, password) in changedPasswords { engine.storePassword(password, for: id) }
        UserDefaults.standard.set(appearance.rawValue, forKey: Appearance.key)
        appearance.apply()
        dismiss()
    }
}

// MARK: - Servers

private struct ServersPane: View {
    @Environment(Engine.self) private var engine
    @Binding var servers: [ServerConfig]
    @Binding var passwords: [UUID: String]
    @State private var selection: ServerConfig.ID?

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
            VStack(alignment: .leading, spacing: 6) {
                Table($servers, selection: $selection) {
                    TableColumn("") { $server in
                        Toggle("Enabled", isOn: $server.enabled).labelsHidden().help("Use this server")
                    }
                    .width(18)
                    TableColumn("Server Name") { $server in
                        Text(server.displayName.isEmpty ? "New Server" : server.displayName)
                    }
                }
                .alternatingRowBackgrounds()
                AddRemoveButtons(add: add, remove: remove, canRemove: selection != nil)
            }
            .frame(width: 190)

            if let id = selection, servers.contains(where: { $0.id == id }) {
                ServerEditor(server: binding(for: id), password: password(for: id), status: engine.serverStatus[id])
                    .id(id)
            } else {
                NothingSelected(title: "No Server Selected", hint: "Add your Usenet provider with the + button.")
            }
        }
        .onAppear { selection = selection ?? servers.first?.id }
        .onChange(of: selection, initial: true) { _, id in
            // Each server's password is read from the credential store once; edits stay in the draft until Save.
            if let id, passwords[id] == nil { passwords[id] = engine.password(for: id) }
        }
    }

    /// Looks the server up by id, so a removed server's editor never reads through a stale index.
    private func binding(for id: UUID) -> Binding<ServerConfig> {
        Binding(
            get: { servers.first { $0.id == id } ?? ServerConfig() },
            set: { new in
                if let i = servers.firstIndex(where: { $0.id == id }) { servers[i] = new }
            })
    }

    private func password(for id: UUID) -> Binding<String> {
        Binding(
            get: { passwords[id] ?? "" },
            set: { passwords[id] = $0 })
    }

    private func add() {
        let server = ServerConfig()
        servers.append(server)
        passwords[server.id] = ""
        selection = server.id
    }

    private func remove() {
        guard let id = selection else { return }
        servers.removeAll { $0.id == id }
        passwords[id] = nil
        selection = servers.first?.id
    }
}

private struct ServerEditor: View {
    @Environment(Engine.self) private var engine
    @Binding var server: ServerConfig
    @Binding var password: String
    var status: ServerStatus?
    /// What the server said, and whether it logged in (green) or failed (red).
    @State private var testResult: (text: String, ok: Bool)?
    @State private var testing = false

    var body: some View {
        // One form, as in the egui app: the name first, the connection, the switches and Test Connection last.
        Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 10) {
            GridRow {
                label("Server Name")
                TextField("Server Name", text: $server.name).labelsHidden()
            }
            GridRow {
                label("Server URL")
                HStack {
                    TextField("Server URL", text: $server.host, prompt: Text("news.example.com")).labelsHidden()
                    statusIcon
                }
            }
            GridRow {
                label("Port")
                HStack {
                    TextField("Port", value: $server.port, format: .number.grouping(.never)).labelsHidden().frame(width: 90)
                    Toggle("Use SSL", isOn: $server.useTLS)
                        .onChange(of: server.useTLS) { _, tls in
                            if tls && server.port == 119 { server.port = 563 }
                            if !tls && server.port == 563 { server.port = 119 }
                        }
                }
            }
            GridRow {
                label("Username")
                TextField("Username", text: $server.username).labelsHidden()
            }
            GridRow {
                label("Password")
                SecureField("Password", text: $password).labelsHidden()
            }
            GridRow {
                label("Connections")
                HStack {
                    TextField("Connections", value: $server.connections, format: .number).labelsHidden().frame(width: 90)
                    Stepper("Connections", value: $server.connections, in: 1...100).labelsHidden()
                }
            }
            GridRow {
                Color.clear.gridCellUnsizedAxes([.horizontal, .vertical])
                HStack(spacing: 16) {
                    Toggle("Enabled", isOn: $server.enabled)
                    Toggle("Backup Server", isOn: $server.isBackup)
                        .help("Only used for articles the primary servers don't have")
                }
            }
            GridRow {
                Color.clear.gridCellUnsizedAxes([.horizontal, .vertical])
                VStack(alignment: .leading, spacing: 6) {
                    Button(testing ? "Testing…" : "Test Connection", action: test).disabled(testing || server.host.isEmpty)
                    if let testResult {
                        Text(testResult.text).font(.caption).foregroundStyle(testResult.ok ? Color.green : .red).lineLimit(3).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            GridRow {
                Text("Passwords are kept in the \(engine.credentialStoreName).")
                    .font(.caption).foregroundStyle(.secondary)
                    .gridCellColumns(2)
                    .padding(.top, 8)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private func label(_ text: String) -> some View {
        Text(text).frame(minWidth: 84, alignment: .trailing).gridColumnAlignment(.trailing)
    }

    /// The live state of the saved server: red with the last error, green while connected.
    @ViewBuilder private var statusIcon: some View {
        if let error = status?.lastError {
            Image(systemName: "xmark.circle.fill").foregroundStyle(.red).help(error)
        } else if (status?.activeConnections ?? 0) > 0 {
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).help("Connected")
        }
    }

    private func test() {
        testing = true
        testResult = nil
        let server = self.server
        let password = self.password
        Task {
            do {
                try await engine.testConnection(server, password: password)
                testResult = ("Connected and logged in.", true)
            } catch {
                testResult = (error.localizedDescription, false)
            }
            testing = false
        }
    }

}

// MARK: - Locations

private struct LocationsPane: View {
    @Environment(Engine.self) private var engine
    @Binding var settings: EngineSettings

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 14, verticalSpacing: 14) {
                GridRow {
                    Text("Download Files To:")
                    FolderRow(url: $settings.downloadFolder)
                }
                GridRow {
                    Color.clear.gridCellUnsizedAxes([.horizontal, .vertical])
                    Text("Tip: don't use a network drive").font(.caption)
                }
                GridRow {
                    Toggle("Move Completed To:", isOn: $settings.moveToCompleted)
                    FolderRow(url: $settings.completedFolder).disabled(!settings.moveToCompleted)
                }
                GridRow {
                    Toggle("Auto Add NZBs From:", isOn: $settings.watchFolderEnabled)
                        .onChange(of: settings.watchFolderEnabled) { _, enabled in
                            // The row shows ~/Downloads until one is chosen; make that the real setting.
                            if enabled && settings.watchFolder == nil { settings.watchFolder = Self.defaultWatchFolder }
                        }
                    FolderRow(url: Binding(
                        get: { settings.watchFolder ?? Self.defaultWatchFolder },
                        set: { settings.watchFolder = $0 }))
                        .disabled(!settings.watchFolderEnabled)
                }
                // par2 and 7-Zip: the bundled ones by default; turned off, the rows choose other files.
                let tools = engine.tools
                let custom = !settings.useBundledTools
                GridRow {
                    Toggle("Use Bundled Tools", isOn: $settings.useBundledTools)
                        .help("The par2 and 7-Zip that come with NZBsweeper, or else the ones installed on this computer")
                        .onChange(of: settings.useBundledTools) { _, bundled in
                            // The rows show the tools in use until others are chosen; make those the real settings.
                            if !bundled {
                                settings.par2Path = settings.par2Path ?? tools.par2
                                settings.sevenZipPath = settings.sevenZipPath ?? tools.sevenZip
                            }
                        }
                    if !custom && !tools.missing.isEmpty {
                        Button("Check Again") { engine.refreshTools() }
                            .help("To install the missing tools: \(tools.installHint)")
                    } else {
                        Color.clear.gridCellUnsizedAxes([.horizontal, .vertical])
                    }
                }
                GridRow {
                    Text("par2:").padding(.leading, 20)
                    ToolRow(url: custom ? settings.par2Path ?? tools.par2 : tools.par2, installHint: tools.installHint) {
                        settings.par2Path = $0
                    }
                }
                .disabled(!custom)
                GridRow {
                    Text("7-Zip:").padding(.leading, 20)
                    ToolRow(url: custom ? settings.sevenZipPath ?? tools.sevenZip : tools.sevenZip, installHint: tools.installHint) {
                        settings.sevenZipPath = $0
                    }
                }
                .disabled(!custom)
                // In the grid, so the Configuration Files row lines up with the folders above.
                GridRow {
                    Toggle("Don't Replace Dots With Spaces in Name", isOn: $settings.dontReplaceDotsWithSpaces)
                        .gridCellColumns(2)
                }
                .padding(.top, 4)
                // Where settings and the queue are kept: shown, not chosen.
                GridRow {
                    Text("Configuration Files:")
                    ConfigFolderRow(url: engine.supportDirectory)
                }
                .padding(.top, 4)
            }
        }
        .padding(.top, 20)
    }

    private static var defaultWatchFolder: URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Downloads", isDirectory: true)
    }
}

// MARK: - Cleanup

private struct CleanupPane: View {
    @Binding var settings: EngineSettings
    @State private var selection: CleanupExpression.ID?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Toggle("Cleanup Files After Download", isOn: $settings.cleanupFiles)
            Table($settings.cleanupExpressions, selection: $selection) {
                TableColumn("") { $row in Toggle("Enabled", isOn: $row.enabled).labelsHidden() }.width(18)
                TableColumn("Name") { $row in TextField("Name", text: $row.name).labelsHidden() }.width(min: 120, ideal: 150)
                TableColumn("Expression") { $row in TextField("Expression", text: $row.expression).labelsHidden() }
            }
            .alternatingRowBackgrounds()
            .disabled(!settings.cleanupFiles)
            HStack {
                Toggle("Cleanup Empty Folders", isOn: $settings.cleanupEmptyFolders)
                Spacer()
                Text("Globs like *.nfo, or /regex/").font(.caption).foregroundStyle(.secondary)
                Button("Restore Defaults") { settings.cleanupExpressions = CleanupExpression.defaults }
                AddRemoveButtons(add: add, remove: { settings.cleanupExpressions.removeAll { $0.id == selection } }, canRemove: selection != nil)
                    .help("Add, or remove the selected rule")
            }
            .disabled(!settings.cleanupFiles)
        }
    }

    private func add() {
        let rule = CleanupExpression(name: "New rule", expression: "*.ext")
        settings.cleanupExpressions.append(rule)
        selection = rule.id
    }
}

// MARK: - Remote

private struct RemotePane: View {
    @Binding var settings: EngineSettings

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            PreferenceBox(title: "Remote Application Control") {
                Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 10) {
                    GridRow {
                        Text("Remote Applications:").gridColumnAlignment(.trailing)
                        Toggle("Allow Remote Control", isOn: $settings.remoteControlEnabled)
                    }
                    GridRow {
                        Text("Remote API Key:")
                        HStack {
                            Text(settings.remoteAPIKey).font(.body.monospaced()).textSelection(.enabled)
                            Spacer()
                            Button("Generate") { settings.remoteAPIKey = EngineSettings.generateAPIKey() }
                        }
                    }
                    GridRow {
                        Text("Remote Server Port:")
                        TextField("Port", value: $settings.remotePort, format: .number.grouping(.never)).labelsHidden().frame(width: 100)
                    }
                    GridRow {
                        Text("Security:")
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Only accept connections from IP addresses:")
                            TextField("Whitelist", text: $settings.remoteWhitelist, prompt: Text("Any address")).labelsHidden()
                            // Verbatim: as a literal, Markdown would turn "*.*" into emphasis.
                            Text(verbatim: "Comma separated. Supported formats: 10.0.0.1, 10.0.*.* or 10.0.0.1/24")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
                .disabled(!settings.remoteControlEnabled)
            }
            Text("Exposes the remote API (level 2.3) over HTTP for Sonarr, Radarr and other tools. Use this computer's address, port \(String(settings.remotePort)) and the API key above.")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

// MARK: - VPN

private struct VPNPane: View {
    @Environment(Engine.self) private var engine
    @Binding var settings: EngineSettings
    /// Read when the pane appears and on Refresh.
    @State private var interfaces: [NetworkInterface] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            PreferenceBox(title: "VPN") {
                Toggle("Show Whether Downloads Go Through a VPN", isOn: $settings.vpnCheck)
                Text("The VPN item in the toolbar and a shield in the status bar show whether the connections to your servers go through a VPN. Checked every few seconds.")
                    .font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 20)
                Toggle("Kill Switch: Only Download Through a VPN", isOn: $settings.vpnOnly)
                    .help("No download starts while the VPN is not connected; with it connected, downloads go through it alone")
                    .padding(.top, 6)
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Connection:")
                        Picker("Connection", selection: $settings.vpnInterface) {
                            Text("Any VPN").tag("")
                            ForEach(interfaces) { i in
                                Text(i.isVPN ? "\(i.label)  –  VPN" : i.label).tag(i.name)
                            }
                            // The chosen one while it is not connected.
                            if !settings.vpnInterface.isEmpty && !interfaces.contains(where: { $0.name == settings.vpnInterface }) {
                                Text("\(settings.vpnInterface) (not connected)").tag(settings.vpnInterface)
                            }
                        }
                        .labelsHidden()
                        .frame(width: 300)
                        Button("Refresh") { interfaces = engine.networkInterfaces() }
                            .help("Look for network connections again")
                    }
                    Text("Connections are tied to this network connection. While it is not connected, downloads wait, so nothing goes out over your normal connection.")
                        .font(.caption).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.leading, 20)
                .disabled(!settings.vpnOnly)
            }

            // What the engine found with the saved settings.
            if engine.vpn.state != .off {
                VStack(alignment: .leading, spacing: 2) {
                    Text(engine.vpn.summary).foregroundStyle(statusColor)
                    ForEach(engine.vpn.details, id: \.self) { Text($0).font(.caption).foregroundStyle(.secondary) }
                }
            }

            PreferenceBox(title: "Network Connections") {
                if interfaces.isEmpty {
                    Text("None found").foregroundStyle(.secondary)
                }
                // Fixed columns that cut long names short, as in the egui app, so the sheet keeps its width.
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(interfaces) { i in
                        HStack(spacing: 8) {
                            Text(i.label)
                                .lineLimit(1).truncationMode(.tail)
                                .frame(width: 330, alignment: .leading)
                                .help(i.label)
                            Text(i.addresses.joined(separator: ", "))
                                .font(.caption).foregroundStyle(.secondary)
                                .lineLimit(1).truncationMode(.tail)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .help(i.addresses.joined(separator: "\n"))
                            Text(i.isVPN ? "VPN" : "").font(.caption).foregroundStyle(.green).frame(width: 30, alignment: .leading)
                        }
                    }
                }
            }
            Text("Whether a connection is a VPN is told from its kind and name (WireGuard, OpenVPN, tunnels). Looking up server names (DNS) goes the way the system sends it.")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .onAppear { interfaces = engine.networkInterfaces() }
    }

    private var statusColor: Color {
        switch engine.vpn.state {
        case .protected: .green
        case .exposed: .orange
        case .blocked: .red
        default: .secondary
        }
    }
}

// MARK: - View

private struct ViewPane: View {
    @Binding var appearance: Appearance

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            PreferenceBox(title: "Appearance") {
                Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 10) {
                    GridRow {
                        Text("Mode:").gridColumnAlignment(.trailing)
                        Picker("Mode", selection: $appearance) {
                            ForEach(Appearance.allCases) { Text($0.title).tag($0) }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .fixedSize()
                    }
                }
            }
            Text("System follows the light or dark mode of the operating system, also when it changes.")
                .font(.callout).foregroundStyle(.secondary)
        }
    }
}

// MARK: - Advanced

private struct AdvancedPane: View {
    @Binding var settings: EngineSettings

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
            PreferenceBox(title: "Smart Downloading") {
                Toggle(isOn: $settings.smartDownloading) {
                    Text("Smart Downloading").fontWeight(.bold)
                }
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(["Minimizes download size", "Verification and Repair", "Join and Extract archives",
                             "Cleanup of junk files", "Move to desired location"], id: \.self) { Text("• \($0)") }
                }
                .padding(.leading, 20)
                Group {
                    Toggle("Automatically Start Processing", isOn: $settings.postProcessingAutomatic)
                    Toggle("Low CPU Priority Processing", isOn: $settings.lowPriorityPostProcessing)
                    Toggle("Recursive Extraction", isOn: $settings.recursiveExtraction)
                    Toggle("Skip PAR2 check if not damaged", isOn: $settings.smartCheck)
                }
                .padding(.leading, 20)
                Toggle("Do Not Download Video Samples", isOn: $settings.skipSampleFiles)
            }
            VStack(alignment: .leading, spacing: 10) {
                PreferenceBox(title: "Automatic Pause Downloads") {
                    Toggle("Pause All Added Downloads", isOn: $settings.pauseAddedDownloads)
                    Toggle("With password", isOn: $settings.pausePasswordProtected)
                }
                PreferenceBox(title: "Other tweaks") {
                    Toggle("Don't Create Folder For One File", isOn: $settings.noFolderForOneFileResult)
                    Toggle("Delete NZB File After Add", isOn: $settings.deleteNZBAfterAdd)
                    Toggle("Auto Remove Completed", isOn: $settings.autoRemoveCompleted)
                    Toggle("Prevent Sleep While Downloading", isOn: $settings.preventSleepWhileDownloading)
                }
            }
        }
    }
}
