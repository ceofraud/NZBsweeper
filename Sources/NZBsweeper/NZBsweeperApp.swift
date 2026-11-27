import SwiftUI
import UniformTypeIdentifiers
import UserNotifications
import NZBsweeperEngine

@main
struct NZBsweeperApp: App {
    @NSApplicationDelegateAdaptor private var appDelegate: AppDelegate

    var body: some Scene {
        Window("NZBsweeper", id: "main") {
            ContentView()
                .environment(appDelegate.engine)
                .environment(appDelegate.state)
                .frame(minWidth: 640, minHeight: 400)
        }
        .defaultSize(width: 900, height: 560)
        .commands { NZBsweeperCommands(engine: appDelegate.engine, state: appDelegate.state) }
    }
}

/// Window-level UI state the menus also reach.
@MainActor @Observable
final class AppState {
    var showingPreferences = false
    /// The pane the preferences open on; the toolbar's VPN item opens the VPN pane.
    var preferencesPane: PreferencesSheet.Pane = .servers
    var showingScheduler = false
    var showingGroups = false
    var showingSpeedLimit = false
    /// Opens the toolbar's ☰ menu, for View › Hamburger menu (⌘B); set by the menu's button.
    @ObservationIgnored var openFunctionMenu: (() -> Void)?
}

let supportURL = URL(string: "https://github.com/ceofraud/NZBsweeper/issues")!

/// Keys of the View menu toggles.
enum ViewOption {
    static let fileList = "showFileList"
    static let filterBar = "showFilterBar"
    static let statsBar = "showStatsBar"
    static let infoPanel = "showInfoPanel"
}

/// The appearance chosen in Preferences › View: the system's light/dark mode, or always one of them.
enum Appearance: String, CaseIterable, Identifiable {
    case system, light, dark
    static let key = "appearance"
    var id: Self { self }
    var title: String { rawValue.capitalized }

    static var stored: Appearance {
        UserDefaults.standard.string(forKey: key).flatMap(Appearance.init) ?? .system
    }

    /// Sets it app-wide, so sheets, alerts, menus and the title bar follow too; nil follows the system.
    @MainActor func apply() {
        NSApp.appearance = switch self {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
    }
}

extension FocusedValues {
    /// The jobs selected in the queue, for Edit › Remove.
    @Entry var selectedJobIDs: Set<UUID>?
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    // NZBSWEEPER_SUPPORT_DIR keeps test runs away from the real queue and settings.
    let engine = Engine(supportDirectory: ProcessInfo.processInfo.environment["NZBSWEEPER_SUPPORT_DIR"].map { URL(fileURLWithPath: $0, isDirectory: true) })
    let state = AppState()

    func applicationDidFinishLaunching(_ notification: Notification) {
        // SwiftPM executables launch as background processes unless told otherwise.
        NSApp.setActivationPolicy(.regular)
        Appearance.stored.apply()
        NSApp.activate()
        setUpNotifications()
        engine.start()
        // ⌘⌫ clears the finished downloads, but not while typing (where it deletes to the
        // line's start) or in a sheet; as a menu key equivalent it would fire in text fields too.
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [engine] event in
            let window = NSApp.keyWindow
            guard event.keyCode == 51, event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
                  let window, window.attachedSheet == nil, window.sheetParent == nil,
                  !(window.firstResponder is NSText) else { return event }
            engine.clearFinished()
            return nil
        }
        // SwiftUI puts its own menus after View; Transfers belongs right after the app menu.
        DispatchQueue.main.async { Self.moveTransfersMenu() }
        NotificationCenter.default.addObserver(forName: NSMenu.didAddItemNotification, object: nil, queue: .main) { note in
            let id = (note.object as AnyObject?).map(ObjectIdentifier.init)
            MainActor.assumeIsolated {
                if let menu = NSApp.mainMenu, id == ObjectIdentifier(menu) { Self.moveTransfersMenu() }
            }
        }
    }

    private static func moveTransfersMenu() {
        guard let menu = NSApp.mainMenu, let index = menu.items.firstIndex(where: { $0.title == "Transfers" }), index != 1 else { return }
        let item = menu.items[index]
        menu.removeItem(at: index)
        menu.insertItem(item, at: 1)
    }

    private func setUpNotifications() {
        // UNUserNotificationCenter throws for a bare executable (`swift run`); only the .app bundle gets notifications.
        guard Bundle.main.bundleIdentifier != nil else { return }
        UNUserNotificationCenter.current().delegate = self
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
        engine.onJobFinished = { job in
            let content = UNMutableNotificationContent()
            content.title = job.state == .done ? "Download finished" : "Download failed"
            content.body = job.state == .done ? job.title : "\(job.title): \(job.statusText)"
            content.sound = .default
            UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: job.id.uuidString, content: content, trigger: nil))
        }
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        addNZBs(urls, to: engine)
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Task {
            await engine.stop()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }
}

/// The menu bar as the egui app installs it (native_menu.rs). The Edit menu keeps the system's text
/// editing items, which the search field needs.
struct NZBsweeperCommands: Commands {
    let engine: Engine
    let state: AppState
    @FocusedValue(\.selectedJobIDs) private var selection
    @AppStorage(ViewOption.fileList) private var showFileList = true
    @AppStorage(ViewOption.filterBar) private var showFilterBar = false
    @AppStorage(ViewOption.statsBar) private var showStatsBar = false
    @AppStorage(ViewOption.infoPanel) private var showInfoPanel = true
    @Environment(\.openURL) private var openURL

    var body: some Commands {
        CommandGroup(replacing: .appSettings) {
            Button("Settings…", systemImage: "gear") { state.showingPreferences = true }
                .keyboardShortcut(",")
        }
        CommandGroup(replacing: .newItem) {}
        CommandMenu("Transfers") {
            Button("Open NZB File...", systemImage: "folder") { openNZBPanel(engine: engine) }
                .keyboardShortcut("o")
            Divider()
            Button("Pause All", systemImage: "pause") { engine.pauseAll() }
                .keyboardShortcut("p")
            Button("Resume All Paused", systemImage: "arrow.clockwise") { engine.resumeAll() }
                .keyboardShortcut("r")
            Divider()
            Menu("Sort Queue", systemImage: "arrow.up.arrow.down") {
                Button("Age") { engine.sortQueue(by: .age) }
                Button("Size") { engine.sortQueue(by: .size) }
                Button("Name") { engine.sortQueue(by: .name) }
                Button("Remaining") { engine.sortQueue(by: .remaining) }
            }
            Divider()
            Button("Clear Finished", systemImage: "trash") { engine.clearFinished() }
                .keyboardShortcut("e")
            Button("Cancel All", systemImage: "xmark") { confirmCancelAll(engine: engine) }
                .keyboardShortcut("k")
                .disabled(!engine.jobs.contains { !$0.state.isFinished })
        }
        CommandGroup(after: .pasteboard) {
            Divider()
            // ⌫ and ⌘⌫ stay with the queue (ContentView): as key equivalents they would also fire while typing.
            Button("Delete Finished", systemImage: "trash") { engine.clearFinished() }
            Button("Remove", systemImage: "xmark.square") {
                for job in engine.jobs where selection?.contains(job.id) == true { engine.remove(job, deleteFiles: false) }
            }
            .disabled(selection?.isEmpty ?? true)
        }
        CommandGroup(replacing: .toolbar) {
            Button("Toggle Filelist", systemImage: "doc") { showFileList.toggle() }
                .keyboardShortcut("d")
            Button("Toggle Filter Bar", systemImage: "magnifyingglass") { showFilterBar.toggle() }
                .keyboardShortcut("i")
            Button("Toggle Stats Bar", systemImage: "chart.bar") { showStatsBar.toggle() }
                .keyboardShortcut("s")
            Button("Toggle Info Panel", systemImage: "info.circle") { showInfoPanel.toggle() }
                .keyboardShortcut("j")
            Divider()
        }
        CommandGroup(after: .toolbar) {
            Button("Hamburger menu", systemImage: "line.3.horizontal") { state.openFunctionMenu?() }
                .keyboardShortcut("b")
        }
        CommandGroup(before: .windowList) {
            Button("Preferences", systemImage: "gear") { state.showingPreferences = true }
                .keyboardShortcut(",")
            Button("Scheduler", systemImage: "clock") { state.showingScheduler = true }
                .keyboardShortcut("y")
            Button("Groups", systemImage: "tag") { state.showingGroups = true }
                .keyboardShortcut("g")
            Divider()
        }
        CommandGroup(replacing: .help) {
            Button("NZBsweeper Support", systemImage: "questionmark.circle") { openURL(supportURL) }
        }
    }
}

@MainActor
func openNZBPanel(engine: Engine) {
    let panel = NSOpenPanel()
    panel.allowsMultipleSelection = true
    panel.allowedContentTypes = [UTType(filenameExtension: "nzb") ?? .xml]
    guard panel.runModal() == .OK else { return }
    addNZBs(panel.urls, to: engine)
}

/// Asks the remove question for every unfinished download and removes them as answered.
@MainActor
func confirmCancelAll(engine: Engine) {
    let active = engine.jobs.filter { !$0.state.isFinished }
    guard !active.isEmpty else { return }
    let what = active.count == 1 ? "the unfinished transfer" : "all \(active.count) unfinished transfers"
    // Once the menu that chose it has closed.
    DispatchQueue.main.async {
        guard let deleteFiles = askRemoveQuestion("Are you sure you want to remove \(what)?", what: "NZBs") else { return }
        active.forEach { engine.remove($0, deleteFiles: deleteFiles) }
    }
}

/// Adds NZB files or URLs, telling the user about each one that fails.
@MainActor
func addNZBs(_ urls: [URL], to engine: Engine) {
    for url in urls {
        Task {
            do {
                try await engine.add(nzbURL: url)
            } catch {
                let alert = NSAlert(error: error)
                alert.messageText = "Could not add \(url.lastPathComponent)"
                alert.runModal()
            }
        }
    }
}
