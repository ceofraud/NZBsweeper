import Foundation
import Observation

/// The SwiftUI app's view of the Rust engine (`sweeper-core`, through the UniFFI bindings in
/// `Generated/`). It mirrors the engine's snapshot in observable properties on the main actor and
/// forwards every action. The engine does the work on its own threads.
@MainActor @Observable
public final class Engine {
    public private(set) var jobs: [Job] = []
    /// Edited directly by the views; every change goes to the engine, which saves it.
    public var settings: EngineSettings {
        didSet { if !applyingEngineSettings { push(settings) } }
    }
    /// Bytes per second over all connections, averaged over a few seconds.
    public private(set) var speed = 0
    /// `speed` once per second over the last two minutes, oldest first, for the speed graph.
    public private(set) var speedGraph: [Int] = []
    /// Bytes received from news servers in the current calendar month.
    public private(set) var transferredThisMonth: Int64 = 0
    public private(set) var serverStatus: [UUID: ServerStatus] = [:]
    public private(set) var tools = ExternalTools()
    public private(set) var lastError: String?
    public private(set) var remainingBytes: Int64 = 0
    public private(set) var activeConnections = 0
    public private(set) var totalConnections = 0
    public private(set) var isDownloading = false
    /// Whether downloads go through a VPN (with the VPN check or "only through a VPN" on).
    public private(set) var vpn = VpnStatus()
    /// The configured groups in their order, then other groups jobs are filed under.
    public private(set) var categories: [String] = []
    /// Fired when a job reaches Done or a failure state; the app uses it for notifications.
    @ObservationIgnored public var onJobFinished: ((Job) -> Void)?

    @ObservationIgnored private let core: SweeperEngine
    @ObservationIgnored private var version: UInt64 = 0
    /// The engine's settings revision last read, so the settings are decoded only when they changed.
    @ObservationIgnored private var settingsRevision: UInt64?
    @ObservationIgnored private var applyingEngineSettings = false
    @ObservationIgnored private var fileCache: [UUID: (version: UInt64, files: [JobFile])] = [:]

    public init(supportDirectory: URL? = nil) {
        core = SweeperEngine(supportDirectory: supportDirectory?.path)
        settings = Self.decode(core.settingsJson()) ?? EngineSettings()
        core.setListener(listener: Listener(engine: self))
        refresh()
    }

    // MARK: - Engine → views

    /// Pulls a fresh snapshot when the engine changed.
    func refresh() {
        let s = core.snapshot()
        guard s.version != version else { return }
        version = s.version
        jobs = s.jobs.map(Job.init)
        speed = Int(s.speed)
        speedGraph = s.speedGraph.map { Int($0) }
        transferredThisMonth = s.transferredThisMonth
        serverStatus = Dictionary(uniqueKeysWithValues: s.serverStatus.compactMap { st in
            UUID(uuidString: st.serverId).map { ($0, ServerStatus(activeConnections: Int(st.activeConnections), lastError: st.lastError)) }
        })
        tools = ExternalTools(s.tools)
        lastError = s.lastError
        remainingBytes = s.remainingBytes
        activeConnections = Int(s.activeConnections)
        totalConnections = Int(s.totalConnections)
        isDownloading = s.isDownloading
        vpn = VpnStatus(s.vpn)
        categories = s.categories
        // The engine changes settings too (remote API, speed-limit timer).
        guard s.settingsRevision != settingsRevision else { return }
        settingsRevision = s.settingsRevision
        if let current = Self.decode(core.settingsJson()), current != settings {
            applyingEngineSettings = true
            settings = current
            applyingEngineSettings = false
        }
    }

    private static func decode(_ json: String) -> EngineSettings? {
        try? JSONDecoder().decode(EngineSettings.self, from: Data(json.utf8))
    }

    private func push(_ settings: EngineSettings) {
        guard let data = try? JSONEncoder().encode(settings) else { return }
        do {
            try core.setSettingsJson(json: String(decoding: data, as: UTF8.self))
        } catch {
            lastError = EngineError(error).message
        }
        refresh()
    }

    /// Runs an engine call and shows its effect right away.
    private func act(_ body: (SweeperEngine) -> Void) {
        body(core)
        refresh()
    }

    // MARK: - Lifecycle

    public func start() { act { $0.start() } }

    /// Stops downloading and processing and writes the queue.
    public func stop() async {
        let core = self.core
        await Task.detached { core.stop() }.value
    }

    public func clearError() { act { $0.clearError() } }
    public func refreshTools() { act { $0.refreshTools() } }

    // MARK: - Adding

    /// Adds an `.nzb` file or downloads one from an http(s) URL.
    @discardableResult
    public func add(nzbURL url: URL) async throws -> UUID? {
        let id: String
        do {
            id = url.isFileURL ? try core.addNzbFile(path: url.path) : try await core.addNzbUrl(url: url.absoluteString)
        } catch {
            throw EngineError(error)
        }
        refresh()
        return UUID(uuidString: id)
    }

    @discardableResult
    public func add(nzbData data: Data, fileName: String) throws -> UUID? {
        do {
            let id = try core.addNzbData(data: data, fileName: fileName)
            refresh()
            return UUID(uuidString: id)
        } catch {
            throw EngineError(error)
        }
    }

    // MARK: - Queue

    public func pause(_ job: Job) { act { $0.pause(job: job.id.uuidString) } }
    public func resume(_ job: Job) { act { $0.resume(job: job.id.uuidString) } }
    public func pauseAll() { act { $0.pauseAll() } }
    public func resumeAll() { act { $0.resumeAll() } }
    public func startProcessing(_ job: Job) { act { $0.startProcessing(job: job.id.uuidString) } }
    public func setCategory(_ category: String?, for job: Job) { act { $0.setCategory(job: job.id.uuidString, category: category) } }
    public func setPassword(_ password: String, for job: Job) { act { $0.setJobPassword(job: job.id.uuidString, password: password) } }
    public func remove(_ job: Job, deleteFiles: Bool) { act { $0.remove(job: job.id.uuidString, deleteFiles: deleteFiles) } }
    public func clearFinished() { act { $0.clearFinished() } }
    public func move(_ job: Job, to index: Int) { act { $0.moveJob(job: job.id.uuidString, to: UInt32(max(0, index))) } }
    public func moveUp(_ job: Job) { act { $0.moveUp(job: job.id.uuidString) } }
    public func moveDown(_ job: Job) { act { $0.moveDown(job: job.id.uuidString) } }
    public func moveToTop(_ job: Job) { act { $0.moveToTop(job: job.id.uuidString) } }
    public func moveToBottom(_ job: Job) { act { $0.moveToBottom(job: job.id.uuidString) } }
    public func setPriority(_ priority: JobPriority, for job: Job) { act { $0.setPriority(job: job.id.uuidString, priority: Int32(priority.rawValue)) } }

    public enum SortKey { case name, size, age, remaining }

    public func sortQueue(by key: SortKey) {
        let ffi: FfiSortKey = switch key {
        case .name: .name
        case .size: .size
        case .age: .age
        case .remaining: .remaining
        }
        act { $0.sortQueue(key: ffi) }
    }

    /// Applies an edited group list: jobs follow renamed groups and leave removed ones.
    public func updateGroups(_ groups: [DownloadGroup]) {
        guard let data = try? JSONEncoder().encode(groups) else { return }
        do {
            try core.updateGroupsJson(json: String(decoding: data, as: UTF8.self))
        } catch {
            lastError = EngineError(error).message
        }
        refresh()
    }

    // MARK: - Files

    /// The files of a job, in download order. Cached until the engine changes.
    public func files(of job: Job) -> [JobFile] {
        if let cached = fileCache[job.id], cached.version == version { return cached.files }
        let files = core.jobFiles(job: job.id.uuidString).map(JobFile.init)
        fileCache = [job.id: (version, files)]
        return files
    }

    /// Skips a file, or fetches a held-back one (e.g. a PAR2 volume).
    public func setSkipped(_ skipped: Bool, file: JobFile, in job: Job) {
        act { $0.setSkipped(job: job.id.uuidString, file: file.id.uuidString, skipped: skipped) }
    }

    /// Fetches every held-back PAR2 file of a job.
    public func fetchRecoveryFiles(of job: Job) { act { $0.fetchRecoveryFiles(job: job.id.uuidString) } }

    public func canChangeFiles(of job: Job) -> Bool { job.canChangeFiles }

    // MARK: - Servers

    /// The stored password of a server ("" when none).
    public func password(for server: UUID) -> String { core.password(server: server.uuidString) }

    /// Stores (or, when empty, removes) a server password and reconnects that server.
    public func storePassword(_ password: String, for server: UUID) {
        do {
            try core.setPassword(server: server.uuidString, password: password)
        } catch {
            lastError = EngineError(error).message
        }
    }

    public func reloadServer(_ id: UUID) { act { $0.reloadServer(server: id.uuidString) } }

    /// Where passwords are kept ("credentials file").
    public var credentialStoreName: String { core.credentialStoreName() }

    /// The folder with the settings and the queue.
    public var supportDirectory: URL { URL(fileURLWithPath: core.supportDirectory(), isDirectory: true) }

    /// The network interfaces that are up, VPNs first, for choosing the one downloads go through.
    public func networkInterfaces() -> [NetworkInterface] { core.networkInterfaces().map(NetworkInterface.init) }

    /// Connects and logs in once, for "Test Connection".
    public func testConnection(_ server: ServerConfig, password: String) async throws {
        let json = String(decoding: try JSONEncoder().encode(server), as: UTF8.self)
        do {
            try await core.testConnection(serverJson: json, password: password)
        } catch {
            throw EngineError(error)
        }
    }
}

/// Receives engine callbacks on engine threads and hands them to the main actor.
private final class Listener: EngineListener, @unchecked Sendable {
    private weak var engine: Engine?

    init(engine: Engine) {
        self.engine = engine
    }

    func changed() {
        Task { @MainActor [weak self] in self?.engine?.refresh() }
    }

    func jobFinished(job: FfiJob) {
        let finished = Job(job)
        Task { @MainActor [weak self] in
            self?.engine?.refresh()
            self?.engine?.onJobFinished?(finished)
        }
    }
}
