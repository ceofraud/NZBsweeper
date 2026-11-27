import SwiftUI
import NZBsweeperEngine

/// Files of the selected NZB with their Finder icons, with skip/unskip.
struct FileListView: View {
    @Environment(Engine.self) private var engine
    let job: Job?

    var body: some View {
        List(job.map { engine.files(of: $0) } ?? []) { file in
            // The egui app's rows: a small icon, the name and its state in 11 and 10 points, both in the
            // name's color (gray when skipped).
            HStack(spacing: 3) {
                Image(nsImage: FileIcon.image(forFileName: file.name))
                    .resizable()
                    .frame(width: 24, height: 24)
                    .opacity(file.isSkipped ? 0.45 : 1)
                VStack(alignment: .leading, spacing: 0) {
                    Text(file.name).font(.system(size: 11)).lineLimit(1)
                        .foregroundStyle(file.isSkipped ? .secondary : .primary)
                    Text(detail(file)).font(.system(size: 10)).lineLimit(1)
                        .foregroundStyle(file.crcFailed && file.isComplete ? Color.orange : file.isSkipped ? .secondary : .primary)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 31, maxHeight: 31, alignment: .leading)
            .contentShape(Rectangle())
            .help(file.name)
            // Once done, a double click shows the file in Finder.
            .onTapGesture(count: 2) {
                if let job, let url = doneFileURL(file, in: job) {
                    NSWorkspace.shared.activateFileViewerSelecting([url])
                }
            }
            .contextMenu {
                if let job {
                    if !engine.canChangeFiles(of: job) {
                        Text("Files can't change while processing or once done")
                    } else if file.isSkipped {
                        Button("Unskip") { engine.setSkipped(false, file: file, in: job) }
                    } else if !file.isComplete {
                        Button("Skip") { engine.setSkipped(true, file: file, in: job) }
                    }
                }
            }
        }
        .listStyle(.plain)
        .alternatingRowBackgrounds()
    }

    /// Where a finished job's file is on disk: inside its folder, or the single file the download was
    /// unwrapped to. Nil while the job runs, when the list still shows the NZB's files.
    private func doneFileURL(_ file: JobFile, in job: Job) -> URL? {
        guard job.state == .done else { return nil }
        let base = job.completedPath ?? job.workingDirectory
        var isDirectory: ObjCBool = false
        let exists = FileManager.default.fileExists(atPath: base.path, isDirectory: &isDirectory)
        return exists && isDirectory.boolValue ? base.appendingPathComponent(file.name) : base
    }

    /// "Done (5.6 GB)", "Downloading 40% (1.2 GB)", "Skipped (300 MB)".
    private func detail(_ file: JobFile) -> String {
        let size = Format.bytes(file.totalBytes)
        if file.isSkipped { return "Skipped (\(size))" }
        if file.isComplete {
            return file.failedArticles > 0 ? "Done, \(file.failedArticles) articles missing (\(size))" : "Done (\(size))"
        }
        guard file.downloadedBytes > 0, file.totalBytes > 0 else { return "Queued (\(size))" }
        return "Downloading \(Int(Double(file.downloadedBytes) / Double(file.totalBytes) * 100))% (\(size))"
    }
}

/// The download speed of the last two minutes as a filled line, scaled to its peak.
struct SpeedGraph: View {
    var samples: [Int]

    var body: some View {
        let peak = max(samples.max() ?? 0, 1)
        Canvas { context, size in
            guard samples.count > 1 else { return }
            let step = size.width / CGFloat(max(samples.count - 1, 1))
            // The peak reaches 75% of the height, leaving the top for the peak label.
            let scale = size.height * 0.75 / CGFloat(peak)
            var line = Path()
            for (i, sample) in samples.enumerated() {
                let point = CGPoint(x: CGFloat(i) * step, y: size.height - CGFloat(sample) * scale)
                if i == 0 { line.move(to: point) } else { line.addLine(to: point) }
            }
            var area = line
            area.addLine(to: CGPoint(x: CGFloat(samples.count - 1) * step, y: size.height))
            area.addLine(to: CGPoint(x: 0, y: size.height))
            area.closeSubpath()
            context.fill(area, with: .linearGradient(Gradient(colors: [.green.opacity(0.45), .green.opacity(0.08)]),
                                                     startPoint: .zero, endPoint: CGPoint(x: 0, y: size.height)))
            context.stroke(line, with: .color(.green), lineWidth: 1.2)
        }
        .padding(2)
        .background(Color(nsColor: .textBackgroundColor))
        .overlay(alignment: .topTrailing) {
            if (samples.last ?? 0) > 0 || peak > 1 {
                Text(Format.speed(peak)).font(.system(size: 9)).monospacedDigit().foregroundStyle(.secondary).padding(3)
            }
        }
        .overlay(Rectangle().strokeBorder(Color.primary.opacity(0.2)))
        .accessibilityElement()
        .accessibilityLabel("Download speed graph")
        .accessibilityValue(samples.last.map { Format.speed($0) } ?? "")
    }
}

/// Details of the selected download below the queue: its main file's icon,
/// the state (with the size while downloading), the PAR2 files and the recovery blocks they hold, the
/// files (what is left on disk once done) and the post's age.
struct InfoPanel: View {
    @Environment(Engine.self) private var engine
    let job: Job?

    var body: some View {
        let files = job.map { engine.files(of: $0) } ?? []
        HStack(alignment: .top, spacing: 18) {
            // The icon centered on the rows next to it: top-aligned it sat high.
            HStack(alignment: .center, spacing: 18) {
                Group {
                    if let name = job?.mainFileName {
                        Image(nsImage: FileIcon.image(forFileName: name)).resizable()
                    } else {
                        // Nothing selected: a plain folder, as in the original.
                        Image(nsImage: NSWorkspace.shared.icon(for: .folder)).resizable()
                    }
                }
                .frame(width: 46, height: 46)
                Grid(alignment: .leading, horizontalSpacing: 8, verticalSpacing: 1) {
                    row("State", job.map(stateText) ?? "No NZB Selected")
                    row("Repair", job.map { repairText($0, files) })
                    row("Files", job.map { filesText($0, files) })
                    row("Age", job?.postDate.map { Format.age(since: $0) })
                }
                .font(.system(size: 11))
            }
            Spacer(minLength: 0)
            SpeedGraph(samples: engine.speedGraph)
                .frame(width: 100, height: 64)
                .help("Download speed of the last two minutes")
                .frame(maxHeight: .infinity)
        }
        .padding(.leading, 12)
        .padding(.trailing, 5)
        .padding(.vertical, 4)
        .frame(height: 76)
        .background(Palette.infoPanel)
    }

    private func row(_ label: String, _ value: String?) -> some View {
        GridRow {
            Text(label).fontWeight(.bold).frame(minWidth: 44, alignment: .trailing).gridColumnAlignment(.trailing)
            Text(value ?? "-").lineLimit(1)
        }
    }

    private func stateText(_ job: Job) -> String {
        job.state == .downloading ? "\(job.statusText) (\(Format.sizePair(job.downloadedBytes, job.totalBytes)))" : job.statusText
    }

    /// "2 files (7 blocks)": the PAR2 files and the recovery blocks they hold; "-" once done.
    private func repairText(_ job: Job, _ files: [JobFile]) -> String {
        if job.state == .done { return "-" }
        let par2 = files.filter(\.isPar2)
        if par2.isEmpty { return Format.files(0) }
        let blocks = par2.reduce(0) { $0 + Format.par2Blocks($1.name) }
        return "\(Format.files(par2.count)) (\(blocks) blocks)"
    }

    /// "9 files (4 skipped)" while it runs, "3 files" (what is left on disk) once done.
    private func filesText(_ job: Job, _ files: [JobFile]) -> String {
        if job.state == .done || files.isEmpty { return Format.files(files.count) }
        return "\(Format.files(files.count)) (\(files.filter(\.isSkipped).count) skipped)"
    }
}
