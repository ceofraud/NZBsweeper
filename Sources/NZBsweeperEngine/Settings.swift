import Foundation

// The settings model the views edit. The Rust engine stores it; it crosses the FFI as this exact JSON.

public struct ServerConfig: Codable, Sendable, Identifiable, Hashable {
    public var id = UUID()
    public var name = "News Server"
    public var host = ""
    public var port = 563
    public var useTLS = true
    public var username = ""
    public var connections = 10
    public var enabled = true
    /// Backup servers only receive articles that every primary server failed to deliver.
    public var isBackup = false

    public init() {}

    public var displayName: String { name.isEmpty ? host : name }
}

public struct CleanupExpression: Codable, Sendable, Hashable, Identifiable {
    public var id = UUID()
    public var name: String
    /// A glob (`*.nfo`) or a regular expression wrapped in slashes (`/.*sample.*/`), matched case-insensitively.
    public var expression: String
    public var enabled = true

    public init(name: String, expression: String, enabled: Bool = true) {
        self.name = name
        self.expression = expression
        self.enabled = enabled
    }

    public func matches(_ fileName: String) -> Bool {
        guard enabled, !expression.isEmpty else { return false }
        if expression.count > 2, expression.hasPrefix("/"), expression.hasSuffix("/") {
            // Group before anchoring so alternation (`a|b`) applies to the whole name.
            let pattern = "^(?:" + expression.dropFirst().dropLast() + ")$"
            return fileName.range(of: pattern, options: [.regularExpression, .caseInsensitive]) != nil
        }
        return fnmatch(expression.lowercased(), fileName.lowercased(), 0) == 0
    }

    /// Default settings.
    public static let defaults: [CleanupExpression] = [
        .init(name: "Sample files", expression: "/(.*[^a-zA-Z0-9]+)?samples?[^a-zA-Z0-9]+.*/"),
        .init(name: "NZB files", expression: "*.nzb"),
        .init(name: "Repair backups", expression: #"/.*?\.\w{1,4}\.\d{1}/"#),
        .init(name: "Image thumbs", expression: "thumbs.db"),
        .init(name: "OSX attribute files", expression: ".DS_Store"),
        .init(name: "NFO files", expression: "*.nfo"),
        .init(name: "Archive info", expression: "file_id*.diz"),
        .init(name: "MD5 files", expression: "*.md5"),
        .init(name: "SFV files", expression: "*.sfv"),
        .init(name: "ReScene files", expression: "*.srr"),
        .init(name: "HTML files", expression: "*.htm?"),
        .init(name: "Weblink files", expression: "*.url"),
        .init(name: "GIF files", expression: "*.gif"),
        .init(name: "BMP files", expression: "*.bmp"),
        .init(name: "Partial files", expression: "*.partial"),
    ]
}

/// A download group: jobs in it share a color, where they end up, cleanup and priority, and NZBs
/// matching its rules join it when they are added. Jobs refer to their group by name (`Job.category`).
public struct DownloadGroup: Codable, Sendable, Hashable, Identifiable {
    public var id = UUID()
    public var name = "New Group"
    /// `#RRGGBB`; `nil` derives a color from the name.
    public var color: String?
    /// Completed downloads of this group move here instead of the global completed folder.
    public var moveCompletedTo: URL?
    public var cleanup = true
    public var priority: JobPriority = .normal
    public var autoAssign = false
    /// A case-insensitive substring, or a regular expression in slashes (`/S\d+E\d+/`).
    public var nameIncludes = ""
    public var nameExcludes = ""
    public var minSizeMB: Int?
    public var maxSizeMB: Int?

    public init(name: String = "New Group") {
        self.name = name
    }

    /// Whether an NZB with this title (or file name) and download size belongs here by the auto-assign rules.
    public func matches(title: String, fileName: String, bytes: Int64) -> Bool {
        guard autoAssign, !nameIncludes.isEmpty || minSizeMB != nil || maxSizeMB != nil else { return false }
        let names = [title, fileName]
        if !nameIncludes.isEmpty && !names.contains(where: { Self.pattern(nameIncludes, matches: $0) }) { return false }
        if !nameExcludes.isEmpty && names.contains(where: { Self.pattern(nameExcludes, matches: $0) }) { return false }
        let megabytes = bytes / 1_048_576
        if let min = minSizeMB, megabytes < min { return false }
        if let max = maxSizeMB, megabytes > max { return false }
        return true
    }

    static func pattern(_ pattern: String, matches text: String) -> Bool {
        if pattern.count > 2, pattern.hasPrefix("/"), pattern.hasSuffix("/") {
            return text.range(of: String(pattern.dropFirst().dropLast()), options: [.regularExpression, .caseInsensitive]) != nil
        }
        return text.localizedCaseInsensitiveContains(pattern)
    }
}

public struct SchedulerSettings: Codable, Sendable, Hashable {
    public enum Action: String, Codable, Sendable, CaseIterable {
        case pause, speedLimit
    }

    public var enabled = false
    public var action: Action = .pause
    /// Calendar weekday numbers (1 = Sunday … 7 = Saturday) on which the window applies.
    public var weekdays: Set<Int> = Set(1...7)
    public var fromMinutes = 9 * 60
    public var toMinutes = 17 * 60
    public var speedLimitKB = 1000

    public init() {}

    /// Whether `date` falls inside the window; windows may wrap past midnight.
    public func isActive(at date: Date, calendar: Calendar = .current) -> Bool {
        guard enabled else { return false }
        let parts = calendar.dateComponents([.weekday, .hour, .minute], from: date)
        let minutes = (parts.hour ?? 0) * 60 + (parts.minute ?? 0)
        let weekday = parts.weekday ?? 1
        if fromMinutes <= toMinutes {
            return weekdays.contains(weekday) && minutes >= fromMinutes && minutes < toMinutes
        }
        // Overnight window: the part after midnight belongs to the previous day's schedule.
        if minutes >= fromMinutes { return weekdays.contains(weekday) }
        let previous = weekday == 1 ? 7 : weekday - 1
        return minutes < toMinutes && weekdays.contains(previous)
    }
}

public struct EngineSettings: Codable, Sendable, Hashable {
    public var servers: [ServerConfig] = []
    public var groups: [DownloadGroup] = []

    public var downloadFolder = EngineSettings.defaultFolder("Usenet Downloads")
    public var completedFolder = EngineSettings.defaultFolder("Usenet Completed")
    public var moveToCompleted = true
    public var watchFolder: URL?
    public var watchFolderEnabled = false
    public var deleteNZBAfterAdd = false
    public var noFolderForOneFileResult = false
    public var dontReplaceDotsWithSpaces = false

    public var smartDownloading = true
    public var smartCheck = true
    public var skipSampleFiles = false
    public var postProcessingAutomatic = true
    public var recursiveExtraction = true
    public var lowPriorityPostProcessing = true
    public var cleanupFiles = true
    public var cleanupEmptyFolders = true
    public var cleanupExpressions = CleanupExpression.defaults

    public var pauseAddedDownloads = false
    public var pausePasswordProtected = true
    public var autoRemoveCompleted = false

    public var speedLimitEnabled = false
    public var speedLimitKB = 5000
    public var speedLimitUntil: Date?
    public var scheduler = SchedulerSettings()

    public var socketTimeout: TimeInterval = 60
    public var preventSleepWhileDownloading = true

    /// par2 and 7-Zip shipped with the app (or else installed on the computer); off uses the two
    /// files below where they are set.
    public var useBundledTools = true
    public var par2Path: URL?
    public var sevenZipPath: URL?

    public var remoteControlEnabled = false
    public var remotePort = 4321
    public var remoteAPIKey = EngineSettings.generateAPIKey()
    public var remoteWhitelist = ""

    /// Checks every few seconds which network interface leads to each server, for the status bar.
    public var vpnCheck = false
    /// Downloads go through `vpnInterface` alone, and wait while it is not connected.
    public var vpnOnly = false
    /// The interface `vpnOnly` ties connections to; empty for the first VPN found.
    public var vpnInterface = ""

    public init() {}

    static func defaultFolder(_ name: String) -> URL {
        FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask)[0].appendingPathComponent(name, isDirectory: true)
    }

    public static func generateAPIKey() -> String {
        UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
    }

    /// Bytes per second, or `nil` for unlimited. A limit of 0 KB/s counts as no limit.
    public var effectiveSpeedLimit: Int? {
        if scheduler.enabled && scheduler.action == .speedLimit && scheduler.speedLimitKB > 0 && scheduler.isActive(at: Date()) {
            return Self.bytesPerSecond(kilobytes: scheduler.speedLimitKB)
        }
        guard speedLimitEnabled, speedLimitKB > 0 else { return nil }
        if let until = speedLimitUntil, until < Date() { return nil }
        return Self.bytesPerSecond(kilobytes: speedLimitKB)
    }

    /// The limits are typed into number fields, so any value can arrive here.
    private static func bytesPerSecond(kilobytes: Int) -> Int {
        min(kilobytes, Int.max / 1024) * 1024
    }

    /// The configured group a job's category names, ignoring case.
    public func group(named name: String?) -> DownloadGroup? {
        guard let name else { return nil }
        return groups.first { $0.name.caseInsensitiveCompare(name) == .orderedSame }
    }

    public var schedulerPausesDownloads: Bool {
        scheduler.enabled && scheduler.action == .pause && scheduler.isActive(at: Date())
    }
}
