import Foundation

/// One download (NZB) as the views show it. A value snapshot: the engine replaces it on every change.
public struct Job: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let apiID: Int
    public let title: String
    public let nzbFileName: String
    public let state: JobState
    public let statusText: String
    public let isPaused: Bool
    public let priority: JobPriority
    public let password: String?
    public let category: String?
    public let addedDate: Date
    public let postDate: Date?
    /// Where articles are written while downloading and processing.
    public let workingDirectory: URL
    /// Final location after "Move to Completed".
    public let completedPath: URL?
    public let statusDetail: String?
    public let progress: Double
    /// Bytes per second.
    public let speed: Int
    public let totalBytes: Int64
    public let downloadedBytes: Int64
    public let remainingBytes: Int64
    public let totalArticleCount: Int
    public let failedArticleCount: Int
    public let fileCount: Int
    public let skippedFileCount: Int
    public let hasSkippedPar2: Bool
    public let canChangeFiles: Bool
    public let usedSmartPar2Skip: Bool
    /// Extra PAR2 volumes are being fetched for a repair.
    public let awaitingRepairBlocks: Bool
    /// Some downloaded article had a bad size or CRC.
    public let hasDamagedFiles: Bool
    /// The biggest file to download, which names the release's type.
    public let mainFileName: String?

    init(_ f: FfiJob) {
        id = UUID(uuidString: f.id) ?? UUID()
        apiID = Int(f.apiId)
        title = f.title
        nzbFileName = f.nzbFileName
        state = JobState(rawValue: Int(f.state)) ?? .queued
        statusText = f.statusText
        isPaused = f.isPaused
        priority = JobPriority(rawValue: Int(f.priority)) ?? .normal
        password = f.password
        category = f.category
        addedDate = f.addedDate
        postDate = f.postDate
        workingDirectory = URL(fileURLWithPath: f.workingDirectory, isDirectory: true)
        completedPath = f.completedPath.map { URL(fileURLWithPath: $0) }
        statusDetail = f.statusDetail
        progress = f.progress
        speed = Int(f.speed)
        totalBytes = f.totalBytes
        downloadedBytes = f.downloadedBytes
        remainingBytes = f.remainingBytes
        totalArticleCount = Int(f.totalArticleCount)
        failedArticleCount = Int(f.failedArticleCount)
        fileCount = Int(f.fileCount)
        skippedFileCount = Int(f.skippedFileCount)
        hasSkippedPar2 = f.hasSkippedPar2
        canChangeFiles = f.canChangeFiles
        usedSmartPar2Skip = f.usedSmartPar2Skip
        awaitingRepairBlocks = f.awaitingRepairBlocks
        hasDamagedFiles = f.hasDamagedFiles
        mainFileName = f.mainFileName
    }
}

/// One file of a job.
public struct JobFile: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let name: String
    public let subject: String
    public let totalBytes: Int64
    public let downloadedBytes: Int64
    /// Held back by smart downloading (PAR2 recovery volumes) or skipped by the user.
    public let isSkipped: Bool
    public let isComplete: Bool
    public let isPar2: Bool
    public let isPar2Volume: Bool
    public let crcFailed: Bool
    public let articleCount: Int
    public let failedArticles: Int

    init(_ f: FfiFile) {
        id = UUID(uuidString: f.id) ?? UUID()
        name = f.name
        subject = f.subject
        totalBytes = f.totalBytes
        downloadedBytes = f.downloadedBytes
        isSkipped = f.isSkipped
        isComplete = f.isComplete
        isPar2 = f.isPar2
        isPar2Volume = f.isPar2Volume
        crcFailed = f.crcFailed
        articleCount = Int(f.articleCount)
        failedArticles = Int(f.failedArticles)
    }
}

/// Live status of one configured server, for the status bar and settings.
public struct ServerStatus: Sendable, Equatable {
    public var activeConnections = 0
    public var lastError: String?
}

/// Whether downloads go through a VPN, as the engine's VPN check found it.
public struct VpnStatus: Sendable, Equatable {
    public enum State: Sendable, Equatable {
        /// Neither the check nor "only through a VPN" is on.
        case off
        /// The first check has not finished yet.
        case checking
        /// Every server is reached through a VPN, or connections are tied to one.
        case protected
        /// At least one server is reached over an interface that is not a VPN.
        case exposed
        /// Downloads wait: they may only go through a VPN, and it is not connected.
        case blocked
        /// No server to check, or no server's address could be looked up.
        case unknown
    }

    public var state: State = .off
    /// One line: "Downloads go through utun4", …
    public var summary = ""
    /// One line per server: where its connections go.
    public var details: [String] = []

    init() {}

    init(_ f: FfiVpnStatus) {
        state = switch f.state {
        case .off: .off
        case .checking: .checking
        case .protected: .protected
        case .exposed: .exposed
        case .blocked: .blocked
        case .unknown: .unknown
        }
        summary = f.summary
        details = f.details
    }
}

/// A network interface that is up, for choosing the one downloads go through.
public struct NetworkInterface: Sendable, Equatable, Identifiable {
    /// What the system calls it (`utun4`, `en0`); the settings store this.
    public let name: String
    /// The name, with the adapter's description where there is one.
    public let label: String
    public let addresses: [String]
    public let isVPN: Bool

    public var id: String { name }

    init(_ f: FfiNetworkInterface) {
        name = f.name
        label = f.label
        addresses = f.addresses
        isVPN = f.isVpn
    }
}

/// The command-line helpers post-processing uses, as the engine found them.
public struct ExternalTools: Sendable, Equatable {
    public var par2: URL?
    public var sevenZip: URL?
    public var unrar: URL?
    public var missing: [String] = []
    public var installHint = "brew install par2 sevenzip"

    init() {}

    init(_ f: FfiTools) {
        par2 = f.par2.map { URL(fileURLWithPath: $0) }
        sevenZip = f.sevenZip.map { URL(fileURLWithPath: $0) }
        unrar = f.unrar.map { URL(fileURLWithPath: $0) }
        missing = f.missing
        installHint = f.installHint
    }
}

/// An engine error with a message fit for an alert.
public struct EngineError: LocalizedError, Sendable {
    public var message: String
    public var errorDescription: String? { message }

    init(_ error: Error) {
        if case let FfiError.Message(message) = error {
            self.message = message
        } else {
            self.message = error.localizedDescription
        }
    }
}
