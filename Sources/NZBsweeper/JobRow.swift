import SwiftUI
import NZBsweeperEngine

/// One queue entry, laid out like the egui app's: the state and cancel buttons on the left
/// with the priority mark under them, then group dot and title, a striped progress bar, and the status
/// with remaining time, size and percentage underneath. A selected row is a blue gradient.
struct JobRow: View {
    @Environment(Engine.self) private var engine
    let job: Job
    var isSelected = false
    @State private var askingPassword = false

    /// The row's height in the queue.
    static let height: CGFloat = 66

    var body: some View {
        let text = isSelected ? Color.white : Color.primary
        let secondary = isSelected ? Palette.selectionDetail : Color.secondary
        let password = job.state == .passwordProtected
        HStack(alignment: .top, spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                // 5 points apart, as in the egui app.
                HStack(spacing: buttonGap) {
                    stateButton
                    cancelButton
                }
                .padding(.top, 25)
                if job.state.isDownloadPhase {
                    PriorityMark(priority: job.priority).padding(.top, 5)
                }
            }
            .frame(width: 47, alignment: .leading)
            // The list itself insets its rows by about 8 points on each side.
            .padding(.leading, -1)
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 4) {
                    GroupDot(color: GroupColor.nsColor(for: job.category, in: engine.settings))
                        .help(job.category ?? "No group")
                    if password {
                        Button { askingPassword = true } label: {
                            Image(systemName: "lock.fill").font(.system(size: 11)).foregroundStyle(text)
                        }
                        .buttonStyle(.plain)
                        .help("Enter archive password")
                    }
                    // Cut in the middle, so the release group at the end stays visible.
                    Text(job.title).font(.system(size: 13)).foregroundStyle(text).lineLimit(1).truncationMode(.middle)
                        .help("\(job.title) (\(job.priority.label) priority)")
                }
                .frame(height: 25)
                StripedProgressBar(value: job.progress, color: barColor)
                    .padding(.leading, 1)
                    .padding(.top, 1)
                HStack(spacing: 4) {
                    Text(job.statusText)
                        .foregroundStyle(job.state.isFailure && !isSelected ? Color(nsColor: Palette.rgb(0xFF3B30)) : text)
                        .lineLimit(1)
                        .layoutPriority(1)
                    Spacer(minLength: 8)
                    if password {
                        Button("Enter password") { askingPassword = true }.controlSize(.mini)
                    } else {
                        Text(detailText).foregroundStyle(secondary).lineLimit(1).truncationMode(.head)
                    }
                    Text("\(Int(min(job.progress, 1) * 100))%")
                        .foregroundStyle(isSelected ? Palette.selectionPercent : Color.secondary)
                        .frame(width: 40, alignment: .trailing)
                }
                .font(.system(size: 10))
                .frame(height: 15)
                .padding(.top, 3)
            }
            .padding(.top, 2)
            .padding(.trailing, 4)
        }
        .frame(height: Self.height, alignment: .top)
        .contentShape(Rectangle())
        .sheet(isPresented: $askingPassword) { PasswordSheet(job: job) }
    }

    /// Pause or resume; once done, show the files.
    @ViewBuilder private var stateButton: some View {
        if job.state == .done {
            CircleButton(systemImage: "magnifyingglass", help: "Show files") { revealInFinder(job) }
        } else if job.isPaused || job.state == .waitingForUser || job.state.isFailure {
            CircleButton(systemImage: "arrow.clockwise", help: job.state == .waitingForUser ? "Start processing" : "Resume") { engine.resume(job) }
        } else {
            CircleButton(systemImage: "pause.fill", help: "Pause") { engine.pause(job) }
        }
    }

    /// Cancel (asks, since it can delete the files); once done, remove from the list.
    @ViewBuilder private var cancelButton: some View {
        if job.state == .done {
            CircleButton(systemImage: "checkmark", help: "Remove") { engine.remove(job, deleteFiles: false) }
        } else {
            CircleButton(systemImage: "xmark", help: "Cancel") { askToRemove(job, engine: engine) }
        }
    }

    /// The egui app's bar colors (bar_colors): light red failed, gray paused (light blue while it waits to
    /// be processed), green processing, bright green done, light blue downloading.
    private var barColor: NSColor {
        if job.state.isFailure { return Palette.rgb(0xFF8080) }
        if job.isPaused { return job.state == .waitingForUser ? Palette.rgb(0x66B3FF) : Palette.gray(204) }
        if job.state == .done { return Palette.rgb(0x00E633) }
        let processing: [JobState] = [.checking, .repairing, .waitingForFurtherProcessing, .joining, .joiningSplitFiles, .waitingForDecompress,
                                      .decompressing, .decompressFinished, .checkingObfuscation, .cleaningUp, .cleanedUp, .movingToCompleted]
        if processing.contains(job.state) { return Palette.rgb(0x00CC1A) }
        return Palette.rgb(0x4DB3FF)
    }

    /// "(2m 10s) 1.2/5.6 GB" while it waits or downloads (the time only while data arrives), the size otherwise.
    private var detailText: String {
        let eta = job.speed > 0 ? "(\(Format.duration(Double(job.remainingBytes) / Double(job.speed)))) " : ""
        return eta + (job.state.isDownloadPhase ? Format.sizePair(job.downloadedBytes, job.totalBytes) : Format.bytes(job.totalBytes))
    }
}

@MainActor
func revealInFinder(_ job: Job) {
    NSWorkspace.shared.activateFileViewerSelecting([job.completedPath ?? job.workingDirectory])
}

/// The row's menu; items that don't apply are disabled rather than hidden.
struct JobContextMenu: View {
    @Environment(Engine.self) private var engine
    let job: Job

    var body: some View {
        let jobs = engine.jobs
        let position = jobs.firstIndex { $0.id == job.id }
        let first = position == 0
        let last = position.map { $0 + 1 == jobs.count } ?? false
        Button("Move Up") { engine.moveUp(job) }.disabled(first)
        Button("Move Down") { engine.moveDown(job) }.disabled(last)
        Divider()
        Button("Move to Top") { engine.moveToTop(job) }.disabled(first)
        Button("Move to Bottom") { engine.moveToBottom(job) }.disabled(last)
        Button("Download Next") { engine.moveToTop(job) }.disabled(first || job.state.isFinished)
        Divider()
        Button("Reveal in Finder") { revealInFinder(job) }
        Button("Pause") { engine.pause(job) }.disabled(job.isPaused || job.state.isFinished)
        Button("Resume") { engine.resume(job) }.disabled(!job.isPaused)
        if job.state == .waitingForUser {
            Button("Start Processing") { engine.startProcessing(job) }
        }
        Divider()
        Menu("Sort Queue") {
            Button("Age") { engine.sortQueue(by: .age) }
            Button("Size") { engine.sortQueue(by: .size) }
            Button("Name") { engine.sortQueue(by: .name) }
            Button("Remaining") { engine.sortQueue(by: .remaining) }
        }
        Menu("Priority") {
            Picker("Priority", selection: Binding(get: { job.priority }, set: { engine.setPriority($0, for: job) })) {
                ForEach(JobPriority.allCases.reversed(), id: \.self) { Text($0.label).tag($0) }
            }
            .pickerStyle(.inline)
            .labelsHidden()
            // A context menu ignores .disabled on the submenu itself, so its items carry it.
            .disabled(job.state.isFinished)
        }
        .disabled(job.state.isFinished)
        Menu("Group") {
            Picker("Group", selection: Binding(get: { job.category }, set: { engine.setCategory($0, for: job) })) {
                ForEach(engine.categories, id: \.self) { name in
                    Label { Text(name) } icon: { Image(nsImage: GroupColor.swatch(for: name, in: engine.settings)) }.tag(String?.some(name))
                }
                Label { Text("No group") } icon: { Image(nsImage: GroupColor.swatch(for: nil, in: engine.settings)) }.tag(String?.none)
            }
            .pickerStyle(.inline)
            .labelsHidden()
            Divider()
            Button("New Group…") {
                DispatchQueue.main.async {
                    if let name = askForGroupName() { engine.setCategory(name, for: job) }
                }
            }
        }
        Menu("Advanced") {
            Button("Download All PAR2s") { engine.fetchRecoveryFiles(of: job) }
                .disabled(!job.canChangeFiles || !job.hasSkippedPar2)
        }
        Divider()
        Button("Clear Finished") { engine.clearFinished() }.disabled(!jobs.contains { $0.state.isFinished })
        Button("Remove") { engine.remove(job, deleteFiles: false) }
        // Deleting is not undoable: ask first, as the row's cancel button does.
        Button("Remove and Delete Files…") { askToRemove(job, engine: engine) }
    }
}

/// The remove question: the explanation, then "Yes and delete files", "Yes" and "No". Returns
/// nil for No, otherwise whether to delete the files too. Return answers nothing, so deleting files always
/// takes a click; Escape is No.
@MainActor
func askRemoveQuestion(_ question: String, what: String) -> Bool? {
    let alert = NSAlert()
    alert.messageText = question
    alert.informativeText = "Choose “Yes” to remove the \(what) from the queue.\nUse “Yes and delete files” to delete downloaded files as well."
    let delete = alert.addButton(withTitle: "Yes and delete files")
    delete.keyEquivalent = ""
    // Blue, though Return does not choose it.
    delete.bezelColor = .controlAccentColor
    alert.addButton(withTitle: "Yes").keyEquivalent = ""
    alert.addButton(withTitle: "No").keyEquivalent = "\u{1b}"
    switch alert.runModal() {
    case .alertFirstButtonReturn: return true
    case .alertSecondButtonReturn: return false
    default: return nil
    }
}

/// Asks about one download and removes it as answered. Asks once the current event is handled, so a menu
/// that chose it has closed before the alert runs.
@MainActor
func askToRemove(_ job: Job, engine: Engine) {
    DispatchQueue.main.async {
        if let deleteFiles = askRemoveQuestion("Are you sure you want to remove “\(job.title)”?", what: "NZB") {
            engine.remove(job, deleteFiles: deleteFiles)
        }
    }
}

/// Asks for the name of a new group; `nil` when cancelled or left empty.
@MainActor
func askForGroupName() -> String? {
    let alert = NSAlert()
    alert.messageText = "New Group"
    alert.informativeText = "Downloads in a group share its color and can be shown on their own."
    let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 240, height: 24))
    field.placeholderString = "TV Shows"
    alert.accessoryView = field
    alert.window.initialFirstResponder = field
    alert.addButton(withTitle: "Create")
    alert.addButton(withTitle: "Cancel")
    guard alert.runModal() == .alertFirstButtonReturn else { return nil }
    let name = field.stringValue.trimmingCharacters(in: .whitespaces)
    return name.isEmpty ? nil : name
}

struct PasswordSheet: View {
    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    let job: Job
    @State private var password = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Archive Password").font(.headline)
            Text("“\(job.title)” contains password-protected archives.").font(.callout).foregroundStyle(.secondary)
            SecureField("Password", text: $password).onSubmit(apply)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                Button("Extract", action: apply).keyboardShortcut(.defaultAction).disabled(password.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 360)
        .background(Palette.row)
    }

    private func apply() {
        guard !password.isEmpty else { return }
        engine.setPassword(password, for: job)
        dismiss()
    }
}

enum Format {
    /// Binary units with the precision Finder uses: "512 bytes", "12 KB", "1.2 MB", "5.22 GB". Fixed decimals
    /// and a decimal point in every locale, as the egui app writes them (format.rs).
    static func bytes(_ n: Int64) -> String {
        let n = Double(max(n, 0))
        let k = 1024.0
        if n < k { return "\(Int64(n)) bytes" }
        if n < k * k { return fixed(n / k, 0) + " KB" }
        if n < k * k * k { return fixed(n / (k * k), 1) + " MB" }
        if n < k * k * k * k { return fixed(n / (k * k * k), 2) + " GB" }
        return fixed(n / (k * k * k * k), 2) + " TB"
    }

    /// `value` with `decimals` places and a decimal point, whatever the locale.
    private static func fixed(_ value: Double, _ decimals: Int) -> String {
        String(format: "%.\(decimals)f", locale: Locale(identifier: "en_US_POSIX"), value)
    }

    static func speed(_ bytesPerSecond: Int) -> String {
        bytes(Int64(bytesPerSecond)) + "/s"
    }

    static func duration(_ seconds: Double) -> String {
        guard seconds.isFinite, seconds > 0 else { return "–" }
        let f = DateComponentsFormatter()
        f.allowedUnits = seconds >= 3600 ? [.hour, .minute] : [.minute, .second]
        f.unitsStyle = .abbreviated
        return f.string(from: seconds) ?? "–"
    }

    /// "7 days, 19 hours (7 days)", "2 years, 11 months (1088 days)": the two largest units and the whole days,
    /// as a post's age is shown (a year is 365 days, a month 30).
    static func age(since date: Date, now: Date = Date()) -> String {
        let seconds = max(Int(now.timeIntervalSince(date)), 0)
        return "\(twoUnits(seconds)) (\(seconds / 86_400) days)"
    }

    private static func twoUnits(_ seconds: Int) -> String {
        let units: [(Int, String)] = [(31_536_000, "year"), (2_592_000, "month"), (86_400, "day"), (3_600, "hour"), (60, "minute"), (1, "second")]
        func unit(_ n: Int, _ name: String) -> String { n == 1 ? "1 \(name)" : "\(n) \(name)s" }
        guard let i = units.firstIndex(where: { seconds >= $0.0 }), i < units.count - 1 else { return unit(seconds, "second") }
        let (big, bigName) = units[i]
        let (small, smallName) = units[i + 1]
        return "\(unit(seconds / big, bigName)), \(unit(seconds % big / small, smallName))"
    }

    /// "1.2/5.6 GB": both sizes in the unit of the total, for a download's progress.
    static func sizePair(_ done: Int64, _ total: Int64) -> String {
        let totalText = bytes(total)
        guard let space = totalText.lastIndex(of: " ") else { return totalText }
        let unit = String(totalText[totalText.index(after: space)...])
        let divisors: [String: Double] = ["KB": 1024, "MB": pow(1024, 2), "GB": pow(1024, 3), "TB": pow(1024, 4)]
        guard let divisor = divisors[unit] else { return "\(max(done, 0))/\(totalText)" }
        // As many decimals as the total shows, so both numbers read alike ("1.2/5.6 GB").
        let decimals = unit == "KB" ? 0 : unit == "MB" ? 1 : 2
        let value = Double(min(max(done, 0), max(total, 0))) / divisor
        return fixed(value, decimals) + "/" + totalText
    }

    /// "1 file", "3 files".
    static func files(_ n: Int) -> String { n == 1 ? "1 file" : "\(n) files" }

    /// The recovery blocks a PAR2 file holds, from its name: `x.vol03+04.par2` holds 4, the index none.
    static func par2Blocks(_ name: String) -> Int {
        let lower = name.lowercased()
        guard lower.hasSuffix(".par2") else { return 0 }
        let stem = lower.dropLast(5)
        guard let plus = stem.lastIndex(of: "+") else { return 0 }
        return Int(stem[stem.index(after: plus)...]) ?? 0
    }
}
