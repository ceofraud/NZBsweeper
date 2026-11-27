import Foundation

/// NZB lifecycle states. Raw values are persisted in the queue database and exposed by the remote API,
/// so they must stay stable.
public enum JobState: Int, Codable, Sendable, CaseIterable {
    case adding = -1
    case queued = 0
    case downloading = 1
    case waitingForSave = 2
    case saving = 3
    case waitingForProcessing = 4
    case passwordProtected = 5
    case queuedForProcessing = 6
    case waitingForUser = 7
    case checking = 8
    case repairing = 9
    case joining = 10
    case waitingForFurtherProcessing = 11
    case joiningSplitFiles = 12
    case waitingForDecompress = 13
    case decompressing = 14
    case decompressFinished = 15
    case checkingObfuscation = 16
    case waitingForCleanup = 17
    case cleaningUp = 18
    case cleanedUp = 19
    case movingToCompleted = 20
    case movedToCompleted = 21
    case done = 22
    case decompressFailed = 23
    case checkFailed = 24
    case moveFailed = 25
    case badlyEncoded = 26

    public var label: String {
        switch self {
        case .adding: "Adding to Queue"
        case .queued: "Waiting for download"
        case .downloading: "Downloading"
        case .waitingForSave: "Waiting for save"
        case .saving: "Saving"
        case .waitingForProcessing: "Waiting for processing"
        case .passwordProtected: "Password protected archives found"
        case .queuedForProcessing: "Queued for processing"
        case .waitingForUser: "Press Resume for processing"
        case .checking: "Checking"
        case .repairing: "Repairing"
        case .joining, .joiningSplitFiles: "Joining"
        case .waitingForFurtherProcessing: "Waiting for further processing"
        case .waitingForDecompress: "Waiting for decompress"
        case .decompressing: "Decompressing"
        case .decompressFinished: "Decompress finished"
        case .checkingObfuscation: "Checking for obfuscation"
        case .waitingForCleanup: "Waiting for cleanup"
        case .cleaningUp: "Cleaning up"
        case .cleanedUp: "Cleaned up"
        case .movingToCompleted: "Moving to Completed"
        case .movedToCompleted: "Moved to Completed"
        case .done: "Done"
        case .decompressFailed: "Decompress failed"
        case .checkFailed: "Check failed, data corrupt"
        case .moveFailed: "Move failed (disk full?)"
        case .badlyEncoded: "Badly encoded download"
        }
    }

    public var isDownloadPhase: Bool { self == .queued || self == .downloading }
    public var isFinished: Bool { self == .done || isFailure }
    public var isFailure: Bool { [.decompressFailed, .checkFailed, .moveFailed, .badlyEncoded].contains(self) }
    public var isProcessing: Bool { rawValue >= JobState.waitingForProcessing.rawValue && !isFinished && self != .passwordProtected }
}

public enum JobPriority: Int, Codable, Sendable, CaseIterable, Comparable {
    case low = -1
    case normal = 0
    case high = 1

    public var label: String {
        switch self {
        case .low: "Low"
        case .normal: "Normal"
        case .high: "High"
        }
    }

    public static func < (a: JobPriority, b: JobPriority) -> Bool { a.rawValue < b.rawValue }
}
