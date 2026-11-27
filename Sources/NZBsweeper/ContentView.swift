import SwiftUI
import UniformTypeIdentifiers
import NZBsweeperEngine

enum QueueFilter: String, CaseIterable, Identifiable {
    case all = "All", paused = "Paused", downloading = "Downloading", processing = "Processing", finished = "Finished", error = "Error"
    var id: Self { self }

    @MainActor func includes(_ job: Job) -> Bool {
        switch self {
        case .all: true
        case .paused: job.isPaused
        case .downloading: job.state.isDownloadPhase && !job.isPaused
        case .processing: job.state.isProcessing && !job.isPaused
        case .finished: job.state == .done
        case .error: job.state.isFailure || job.state == .passwordProtected
        }
    }
}

/// The group (category) the queue shows, picked from the filter bar's color pill.
enum GroupFilter: Hashable {
    case all, noGroup, named(String)

    @MainActor func includes(_ job: Job) -> Bool {
        switch self {
        case .all: true
        case .noGroup: job.category == nil
        case .named(let name): job.category == name
        }
    }
}

struct ContentView: View {
    @Environment(Engine.self) private var engine
    @Environment(AppState.self) private var state
    @AppStorage(ViewOption.fileList) private var showFileList = true
    @AppStorage(ViewOption.filterBar) private var showFilterBar = false
    @AppStorage(ViewOption.statsBar) private var showStatsBar = false
    @AppStorage(ViewOption.infoPanel) private var showInfoPanel = true
    @State private var filter: QueueFilter = .all
    @State private var group: GroupFilter = .all
    @State private var search = ""
    @State private var selection = Set<Job.ID>()
    @State private var dropTargeted = false
    /// The queue starts with keyboard focus; otherwise AppKit hands it to the Name field.
    @FocusState private var queueFocused: Bool

    private var visibleJobs: [Job] {
        engine.jobs.filter {
            filter.includes($0) && group.includes($0) && (search.isEmpty || $0.title.localizedCaseInsensitiveContains(search))
        }
    }

    private var visibleIDs: [Job.ID] { visibleJobs.map(\.id) }

    /// The download the info panel and file list show: the topmost selected one, also when several are.
    private var selectedJob: Job? {
        visibleJobs.first { selection.contains($0.id) }
    }

    /// As in the original, the queue always has a download selected while it lists any: the selection
    /// keeps only listed downloads, and when nothing is left the first one is selected. ⌘-clicking the
    /// selection still clears it until the list changes.
    private func reconcileSelection() {
        let visible = visibleIDs
        selection.formIntersection(visible)
        if selection.isEmpty, let first = visible.first { selection = [first] }
    }

    var body: some View {
        @Bindable var state = state
        VStack(spacing: 0) {
            // The filter bar continues the title bar: one header with a hairline below it.
            if showFilterBar {
                FilterBar(filter: $filter, group: $group, search: $search)
                    .background(Palette.filterBar)
                Palette.hairline.frame(height: 1)
            }
            // Above the queue, so it is seen with the stats bar hidden too.
            if engine.settings.vpnCheck && engine.settings.vpnOnly && engine.vpn.state == .blocked {
                KillSwitchBanner()
                Palette.hairline.frame(height: 1)
            }
            HSplitView {
                VStack(spacing: 0) {
                    queue.frame(maxHeight: .infinity)
                    if showInfoPanel {
                        // A darker hairline above it.
                        Palette.hairline.frame(height: 1)
                        InfoPanel(job: selectedJob)
                    }
                }
                .frame(minWidth: 400, idealWidth: 520, maxWidth: .infinity, maxHeight: .infinity)
                .layoutPriority(1)
                if showFileList {
                    FileListView(job: selectedJob)
                        .frame(minWidth: 200, idealWidth: 230, maxWidth: 460, maxHeight: .infinity)
                }
            }
            // The stats bar is the window's footer, across the queue and the file list, like a status bar.
            if showStatsBar {
                Palette.hairline.frame(height: 1)
                StatsBar().background(Palette.footer)
            }
        }
        .toolbar { toolbar }
        .toolbar(removing: .title)
        // The title bar: a light gradient (the bars below continue it), the bar color when dark.
        .toolbarBackground(Palette.titleBar, for: .windowToolbar)
        .toolbarBackgroundVisibility(.visible, for: .windowToolbar)
        .defaultFocus($queueFocused, true)
        .task { queueFocused = true } // after AppKit picked its initial first responder
        .focusedSceneValue(\.selectedJobIDs, selection)
        .onChange(of: visibleIDs, initial: true) { reconcileSelection() }
        .task {
            // Nothing works without a news server, so a first launch starts in the preferences.
            if engine.settings.servers.isEmpty { state.showingPreferences = true }
        }
        .onChange(of: showFilterBar) { _, shown in
            // A hidden bar must not keep filtering the queue invisibly.
            if !shown {
                filter = .all
                group = .all
                search = ""
            }
        }
        .onDrop(of: [.fileURL], isTargeted: $dropTargeted, perform: handleDrop)
        .overlay {
            if dropTargeted {
                RoundedRectangle(cornerRadius: 8).strokeBorder(Color.accentColor, lineWidth: 3).padding(4).allowsHitTesting(false)
            }
        }
        .sheet(isPresented: $state.showingPreferences, onDismiss: { state.preferencesPane = .servers }) {
            PreferencesSheet(settings: engine.settings, pane: state.preferencesPane)
        }
        .sheet(isPresented: $state.showingScheduler) {
            SchedulerSheet(scheduler: engine.settings.scheduler)
        }
        .sheet(isPresented: $state.showingGroups) {
            GroupsSheet(groups: engine.settings.groups)
        }
        .sheet(isPresented: $state.showingSpeedLimit) {
            SpeedLimitSheet()
        }
    }

    /// The queue looks the same with or without downloads: an empty list keeps its striped rows.
    private var queue: some View {
        List(selection: $selection) {
            ForEach(visibleJobs) { job in
                let selected = selection.contains(job.id)
                JobRow(job: job, isSelected: selected)
                    .tag(job.id)
                    .contextMenu { JobContextMenu(job: job) }
                    .listRowInsets(EdgeInsets())
                    .listRowSeparator(.hidden)
                    // The selection: a blue gradient instead of the system's highlight (switched off
                    // by NoSelectionHighlight).
                    .listRowBackground(selected ? LinearGradient(colors: [Palette.selectionTop, Palette.selection], startPoint: .top, endPoint: .bottom) : nil)
            }
            .onMove { from, to in
                guard filter == .all && group == .all && search.isEmpty, let index = from.first else { return }
                engine.move(visibleJobs[index], to: to > index ? to - 1 : to)
            }
        }
        .listStyle(.plain)
        .environment(\.defaultMinListRowHeight, JobRow.height)
        .alternatingRowBackgrounds()
        .background(NoSelectionHighlight())
        .focused($queueFocused)
        // ⌫ removes the selection (⌘⌫, which clears the finished downloads, is AppDelegate's).
        .onDeleteCommand {
            for job in engine.jobs where selection.contains(job.id) { engine.remove(job, deleteFiles: false) }
        }
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            WindowTitle()
        }
        ToolbarItem(placement: .primaryAction) {
            // 13 pt apart, as egui's item spacing (8) plus BUTTON_GAP (5).
            HStack(spacing: 13) {
                VPNItem()
                // Add, left of the menu, as in the egui app.
                Button { openNZBPanel(engine: engine) } label: { ToolbarFace(symbol: "+") }
                    .buttonStyle(.plain)
                    .help("Add NZB")
                    .accessibilityLabel("Add NZB")
                FunctionMenu()
            }
        }
    }

    private func handleDrop(_ providers: [NSItemProvider]) -> Bool {
        for provider in providers {
            _ = provider.loadObject(ofClass: URL.self) { url, _ in
                guard let url, url.pathExtension.lowercased() == "nzb" else { return }
                Task { @MainActor in addNZBs([url], to: engine) }
            }
        }
        return true
    }
}

/// Switches off the system's selection highlight of the enclosing list's table, so rows can draw
/// their own gradient.
private struct NoSelectionHighlight: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        DispatchQueue.main.async { Self.apply(from: view) }
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        DispatchQueue.main.async { Self.apply(from: nsView) }
    }

    private static func apply(from view: NSView) {
        // The table is a sibling's descendant: search from the closest ancestor that holds one.
        var ancestor = view.superview
        while let current = ancestor {
            if let table = firstTable(in: current) {
                table.selectionHighlightStyle = .none
                return
            }
            ancestor = current.superview
        }
    }

    private static func firstTable(in view: NSView) -> NSTableView? {
        if let table = view as? NSTableView { return table }
        for sub in view.subviews { if let t = firstTable(in: sub) { return t } }
        return nil
    }
}

/// The window's title, in the text color while the window is active, as the title bar it replaces shows it.
private struct WindowTitle: View {
    @Environment(\.controlActiveState) private var active

    var body: some View {
        Text("NZBsweeper").font(.system(size: 13)).foregroundStyle(active == .inactive ? .secondary : .primary)
    }
}

/// The toolbar buttons: rounded, barely set off from the bar, with a bold dark gray symbol.
struct ToolbarFace: View {
    var symbol: String
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let dark = scheme == .dark
        Text(symbol)
            .font(.system(size: 17, weight: .bold))
            .foregroundStyle(dark ? Color.primary : Color(nsColor: Palette.gray(0x55)))
            .frame(width: 33, height: 20)
            .background(RoundedRectangle(cornerRadius: 6).fill(Color.white.opacity((dark ? 12 : 70) / 255)))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(dark ? Color.white.opacity(30 / 255) : Color.black.opacity(22 / 255)))
            .contentShape(Rectangle())
    }
}

/// The banner above the queue while the VPN check and the kill switch are both on and the VPN is not
/// connected, as in the egui app.
struct KillSwitchBanner: View {
    @Environment(Engine.self) private var engine
    @Environment(AppState.self) private var state

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "xmark.shield.fill").font(.system(size: 14)).foregroundStyle(.red)
            VStack(alignment: .leading, spacing: 1) {
                Text("Kill switch is on and the VPN is off").font(.system(size: 13, weight: .bold))
                Text("No download starts until the VPN is connected again; then they continue on their own.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            .help(engine.vpn.summary)
            Spacer()
            Button("VPN Settings…") {
                state.preferencesPane = .vpn
                state.showingPreferences = true
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(Color.red.opacity(0.12))
    }
}

/// "● VPN" in the toolbar while the VPN check or "only through a VPN" is on, as in the egui app's menu
/// bar: a green dot through a VPN, red when not or while downloads wait for it, gray during the first
/// check. A click opens the VPN settings.
struct VPNItem: View {
    @Environment(Engine.self) private var engine
    @Environment(AppState.self) private var state

    var body: some View {
        let vpn = engine.vpn
        if vpn.state != .off {
            Button {
                state.preferencesPane = .vpn
                state.showingPreferences = true
            } label: {
                HStack(spacing: 4) {
                    Circle().fill(color(vpn.state)).frame(width: 8, height: 8)
                    Text("VPN").font(.system(size: 13))
                }
                .padding(.horizontal, 6)
                .frame(height: 20)
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .help(details(vpn))
            .accessibilityLabel(vpn.state == .protected ? "VPN connected" : "VPN not connected")
        }
    }

    private func color(_ state: VpnStatus.State) -> Color {
        switch state {
        case .protected: .green
        case .checking: .secondary
        default: .red
        }
    }

    /// "VPN", what the check found, then where each server's connections go.
    private func details(_ vpn: VpnStatus) -> String {
        var text = "VPN\n\(vpn.summary)"
        if !vpn.details.isEmpty { text += "\n\n" + vpn.details.joined(separator: "\n") }
        return text
    }
}

/// The toolbar's ☰ menu: queue-wide actions and the scheduler and speed-limit switches.
/// A click on Scheduler or Speed Limit opens its settings; ⌘-click switches it on or off.
/// View › Hamburger menu (⌘B) opens it too.
struct FunctionMenu: View {
    @Environment(Engine.self) private var engine
    @Environment(AppState.self) private var state
    @State private var anchor: NSView?

    var body: some View {
        Button { popUp() } label: { ToolbarFace(symbol: "☰") }
            .buttonStyle(.plain)
            .background(ViewFinder(view: $anchor))
            .help("Other Actions: pause, resume or cancel all downloads, scheduler and speed limit")
            .accessibilityLabel("Other Actions")
            .onAppear { state.openFunctionMenu = { popUp() } }
    }

    /// Shows the menu under the button, its right edge lined up with the button's, as the egui app does.
    private func popUp() {
        guard let anchor else { return }
        let menu = NSMenu()
        menu.autoenablesItems = false
        func add(_ title: String, _ symbol: String, enabled: Bool = true, _ action: @escaping () -> Void) {
            let item = ClosureMenuItem(title: title, action: action)
            item.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
            item.isEnabled = enabled
            menu.addItem(item)
        }
        let jobs = engine.jobs
        add("Pause All", "pause.fill", enabled: jobs.contains { !$0.isPaused && !$0.state.isFinished }) { engine.pauseAll() }
        add("Resume All", "arrow.clockwise", enabled: jobs.contains(where: \.isPaused)) { engine.resumeAll() }
        add("Cancel All", "xmark", enabled: jobs.contains { !$0.state.isFinished }) { confirmCancelAll(engine: engine) }
        // Takes the finished downloads off the list; their files stay.
        add("Clear download list", "trash", enabled: jobs.contains { $0.state.isFinished }) { engine.clearFinished() }
        menu.addItem(.separator())
        let scheduler = engine.settings.scheduler.enabled
        add(scheduler ? "Scheduler (On)" : "Scheduler", scheduler ? "clock.fill" : "clock") {
            if commandHeld { engine.settings.scheduler.enabled.toggle() } else { state.showingScheduler = true }
        }
        let limit = engine.settings.speedLimitEnabled
        add(limit ? "Speed Limit (On)" : "Speed Limit", limit ? "tortoise.fill" : "tortoise") {
            if commandHeld { engine.settings.speedLimitEnabled.toggle() } else { state.showingSpeedLimit = true }
        }
        let hint = NSMenuItem(title: "", action: nil, keyEquivalent: "")
        hint.attributedTitle = NSAttributedString(string: "CMD-click to toggle", attributes: [
            .font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize), .foregroundColor: NSColor.secondaryLabelColor,
        ])
        hint.isEnabled = false
        menu.addItem(hint)
        let x = anchor.bounds.maxX - menu.size.width
        let y = anchor.isFlipped ? anchor.bounds.maxY + 4 : anchor.bounds.minY - 4
        menu.popUp(positioning: nil, at: NSPoint(x: x, y: y), in: anchor)
    }

    /// Whether ⌘ was held for the click that chose the item (the menu's own event carries it).
    private var commandHeld: Bool {
        (NSApp.currentEvent?.modifierFlags ?? NSEvent.modifierFlags).contains(.command)
    }
}

/// A menu item that runs a closure.
final class ClosureMenuItem: NSMenuItem {
    private let run: () -> Void

    init(title: String, action: @escaping () -> Void) {
        run = action
        super.init(title: title, action: #selector(fire), keyEquivalent: "")
        target = self
    }

    required init(coder: NSCoder) { fatalError("not used") }

    @objc private func fire() { run() }
}

/// Hands out the AppKit view behind a SwiftUI view, to anchor a menu to it.
private struct ViewFinder: NSViewRepresentable {
    @Binding var view: NSView?

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        DispatchQueue.main.async { self.view = view }
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {}
}

/// The group pill, filter tabs with their counts, and a name filter, in a thin bar: small
/// text, wide highlights close together.
struct FilterBar: View {
    @Environment(Engine.self) private var engine
    @Binding var filter: QueueFilter
    @Binding var group: GroupFilter
    @Binding var search: String

    var body: some View {
        HStack(spacing: 2) {
            GroupMenu(group: $group)
            // A short vertical line sets the group choice apart from the state tabs.
            Color.primary.opacity(0.25).frame(width: 1, height: 14).padding(.horizontal, 6)
            ForEach(QueueFilter.allCases) { f in
                let count = engine.jobs.filter { f.includes($0) }.count
                // Error only shows up when something failed.
                if f != .error || count > 0 || filter == .error {
                    filterButton(f, count: count)
                }
            }
            Spacer(minLength: 12)
            HStack(spacing: 4) {
                Image(systemName: "magnifyingglass").font(.system(size: 10)).foregroundStyle(.secondary)
                TextField("Name", text: $search).textFieldStyle(.plain).font(.system(size: 11))
                if !search.isEmpty {
                    Button { search = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary) }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Clear filter")
                }
            }
            .padding(.horizontal, 5).padding(.vertical, 1)
            .background(RoundedRectangle(cornerRadius: 5).fill(Color(nsColor: .textBackgroundColor)))
            .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Color.primary.opacity(0.15)))
            .frame(minWidth: 80, maxWidth: 130)
        }
        .frame(height: 20)
        .padding(.leading, 6)
        .padding(.trailing, 10)
        .onChange(of: engine.categories) { _, categories in
            // A group that emptied out would leave the queue looking empty.
            if case .named(let name) = group, !categories.contains(name) { group = .all }
        }
    }

    private func filterButton(_ f: QueueFilter, count: Int) -> some View {
        Button { filter = f } label: {
            Text(count > 0 ? "\(f.rawValue) (\(count))" : f.rawValue)
                .font(.system(size: 10.2))
                .lineLimit(1)
                .fixedSize()
                .padding(.horizontal, 8).padding(.vertical, 2)
                .background(filter == f ? Color.primary.opacity(0.15) : .clear, in: RoundedRectangle(cornerRadius: 5))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(Color.primary.opacity(filter == f ? 1 : 0.52))
        .accessibilityAddTraits(filter == f ? .isSelected : [])
    }
}

/// The color pill at the start of the filter bar: shows one group (category) or all of them.
struct GroupMenu: View {
    @Environment(Engine.self) private var engine
    @Environment(AppState.self) private var state
    @Binding var group: GroupFilter

    var body: some View {
        Menu {
            Picker("Group", selection: $group) {
                item("All", swatch: GroupColor.swatch(for: nil, in: engine.settings, all: true)).tag(GroupFilter.all)
                ForEach(engine.categories, id: \.self) { name in
                    item(name, swatch: GroupColor.swatch(for: name, in: engine.settings)).tag(GroupFilter.named(name))
                }
                item("No group", swatch: GroupColor.swatch(for: nil, in: engine.settings)).tag(GroupFilter.noGroup)
            }
            .pickerStyle(.inline)
            .labelsHidden()
            Divider()
            Button("Configure…") { state.showingGroups = true }
        } label: {
            // The pill, then the chosen group's name ("All" without one) in the tabs' text.
            HStack(spacing: 3) {
                Capsule()
                    .fill(pillColor)
                    .overlay(Capsule().strokeBorder(Color.black.opacity(0.3), lineWidth: 0.5))
                    .frame(width: 19, height: 12)
                Image(systemName: "chevron.up.chevron.down").font(.system(size: 7, weight: .bold)).foregroundStyle(.secondary)
                Text(groupName).font(.system(size: 10.2)).foregroundStyle(.primary).padding(.leading, 2)
            }
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        .help("Show one group (\(groupName))")
        .accessibilityLabel("Group")
        .accessibilityValue(groupName)
    }

    private func item(_ title: String, swatch: NSImage) -> some View {
        Label { Text(title) } icon: { Image(nsImage: swatch) }
    }

    private var pillColor: Color {
        switch group {
        case .all: Color(nsColor: Palette.gray(0xF0))
        case .noGroup: GroupColor.color(for: nil, in: engine.settings)
        case .named(let name): GroupColor.color(for: name, in: engine.settings)
        }
    }

    private var groupName: String {
        switch group {
        case .all: "All"
        case .noGroup: "No group"
        case .named(let name): name
        }
    }
}
