import SwiftUI
import NZBsweeperEngine

/// The title block every settings sheet starts with: a name and what the sheet is for.
struct SheetHeader: View {
    var title: String
    var subtitle: String

    var body: some View {
        // The egui app's header: a 15-point title and the purpose, both in the text color.
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.system(size: 15))
            Text(subtitle)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 20)
        .padding(.top, 20)
        .padding(.bottom, 8)
    }
}

/// A section title over a hairline, as the sheets divide their options.
struct SectionTitle: View {
    var title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.system(size: 13))
            Divider()
        }
    }
}

/// Cancel and a default button at the bottom right of a sheet.
struct SheetButtons: View {
    var confirmTitle = "Save"
    var cancel: () -> Void
    var confirm: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Spacer()
            Button("Cancel", role: .cancel, action: cancel)
                .keyboardShortcut(.cancelAction)
                .frame(minWidth: 80)
            Button(confirmTitle, action: confirm)
                .keyboardShortcut(.defaultAction)
                .frame(minWidth: 80)
        }
    }
}

// MARK: - Scheduler

/// When to pause or limit downloads. Edits a draft; Save applies it.
struct SchedulerSheet: View {
    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    @State private var scheduler: SchedulerSettings
    /// All Days, Weekdays, Weekend — in the order of the preset picker's tags.
    private static let presets: [Set<Int>] = [Set(1...7), [2, 3, 4, 5, 6], [1, 7]]
    private static let days = [(2, "Monday"), (3, "Tuesday"), (4, "Wednesday"), (5, "Thursday"),
                               (6, "Friday"), (7, "Saturday"), (1, "Sunday")]

    init(scheduler: SchedulerSettings) {
        _scheduler = State(initialValue: scheduler)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SheetHeader(title: "Scheduler", subtitle: "Specify moments when to limit or stop downloads")
            Divider().padding(.horizontal, 20)
            VStack(alignment: .leading, spacing: 14) {
                Toggle("Enable scheduler", isOn: $scheduler.enabled)
                Group {
                    VStack(alignment: .leading, spacing: 10) {
                        SectionTitle("Days")
                        HStack {
                            Text("Presets:").fontWeight(.medium)
                            Picker("Presets", selection: preset) {
                                Text("Custom").tag(-1)
                                Text("All Days").tag(0)
                                Text("Weekdays").tag(1)
                                Text("Weekend").tag(2)
                            }
                            .labelsHidden()
                            .fixedSize()
                        }
                        .padding(.leading, 12)
                        Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 6) {
                            GridRow { ForEach(Self.days.prefix(4), id: \.0) { dayToggle($0.0, $0.1) } }
                            GridRow { ForEach(Self.days.dropFirst(4), id: \.0) { dayToggle($0.0, $0.1) } }
                        }
                        .padding(.leading, 12)
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        SectionTitle("Time of Day")
                        HStack(spacing: 24) {
                            DatePicker("From:", selection: minutes(\.fromMinutes), displayedComponents: .hourAndMinute)
                            DatePicker("To:", selection: minutes(\.toMinutes), displayedComponents: .hourAndMinute)
                        }
                        .fixedSize()
                        .padding(.leading, 12)
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        SectionTitle("Limit")
                        Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 8) {
                            GridRow {
                                radio("Enable Speed Limit:", .speedLimit)
                                HStack(spacing: 6) {
                                    TextField("Limit", value: $scheduler.speedLimitKB, format: .number.grouping(.never))
                                        .labelsHidden().frame(width: 90)
                                    Text("KB/s").foregroundStyle(.secondary)
                                }
                                .disabled(scheduler.action != .speedLimit)
                            }
                            GridRow {
                                radio("Pause All Transfers", .pause)
                            }
                        }
                        .padding(.leading, 12)
                    }
                }
                .disabled(!scheduler.enabled)
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 16)
            Spacer(minLength: 0)
            SheetButtons(cancel: { dismiss() }, confirm: save)
                .padding(16)
        }
        .frame(width: 560, height: 460)
        .background(Palette.row)
    }

    private func dayToggle(_ day: Int, _ name: String) -> some View {
        Toggle(name, isOn: Binding(
            get: { scheduler.weekdays.contains(day) },
            set: { on in
                if on { scheduler.weekdays.insert(day) } else { scheduler.weekdays.remove(day) }
            }))
    }

    /// One option of the Limit radio group, as a row of its own so the speed field can sit beside it.
    private func radio(_ title: String, _ action: SchedulerSettings.Action) -> some View {
        Button { scheduler.action = action } label: {
            HStack(spacing: 6) {
                Image(systemName: scheduler.action == action ? "largecircle.fill.circle" : "circle")
                    .foregroundStyle(scheduler.action == action ? Color.accentColor : .secondary)
                Text(title)
            }
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(scheduler.action == action ? [.isSelected] : [])
    }

    private var preset: Binding<Int> {
        Binding(
            get: { Self.presets.firstIndex(of: scheduler.weekdays) ?? -1 },
            set: { preset in
                // "Custom" leaves the days as they are.
                if Self.presets.indices.contains(preset) { scheduler.weekdays = Self.presets[preset] }
            })
    }

    private func minutes(_ key: WritableKeyPath<SchedulerSettings, Int>) -> Binding<Date> {
        Binding(
            get: { Calendar.current.startOfDay(for: Date()).addingTimeInterval(Double(scheduler[keyPath: key]) * 60) },
            set: { date in
                let c = Calendar.current.dateComponents([.hour, .minute], from: date)
                scheduler[keyPath: key] = (c.hour ?? 0) * 60 + (c.minute ?? 0)
            })
    }

    private func save() {
        engine.settings.scheduler = scheduler
        dismiss()
    }
}

// MARK: - Groups

/// Download groups: color, where finished downloads go, priority, and which NZBs join automatically.
struct GroupsSheet: View {
    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    @State private var groups: [DownloadGroup]
    @State private var selection: DownloadGroup.ID?

    init(groups: [DownloadGroup]) {
        _groups = State(initialValue: groups)
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetHeader(title: "Download groups", subtitle: "Group downloads and move to specific location")
            Divider().padding(.horizontal, 20)
            HStack(alignment: .top, spacing: 18) {
                VStack(alignment: .leading, spacing: 6) {
                    Table($groups, selection: $selection) {
                        TableColumn("") { $group in
                            Capsule()
                                .fill(Color(nsColor: color(of: group)))
                                .overlay(Capsule().strokeBorder(Color.black.opacity(0.3), lineWidth: 0.5))
                                .frame(width: 26, height: 14)
                        }
                        .width(30)
                        TableColumn("Group Name") { $group in
                            TextField("Group Name", text: $group.name).labelsHidden()
                        }
                    }
                    .alternatingRowBackgrounds()
                    AddRemoveButtons(add: add, remove: remove, canRemove: selection != nil)
                }
                .frame(width: 220)

                if let id = selection, groups.contains(where: { $0.id == id }) {
                    GroupEditor(group: binding(for: id), defaultFolder: engine.settings.completedFolder)
                        .id(id)
                } else {
                    NothingSelected(title: "No Group Selected", hint: "Add a group with the + button, e.g. TV Shows or Movies.")
                }
            }
            .padding(20)
            SheetButtons(confirmTitle: "Save", cancel: { dismiss() }, confirm: save)
                .padding(.horizontal, 20)
                .padding(.bottom, 16)
        }
        .frame(width: 720, height: 520)
        .background(Palette.row)
        .onAppear { selection = selection ?? groups.first?.id }
    }

    private func color(of group: DownloadGroup) -> NSColor {
        group.color.flatMap(NSColor.init(hex:)) ?? GroupColor.paletteColor(for: group.name)
    }

    /// Looks the group up by id, so a removed group's editor never reads through a stale index.
    private func binding(for id: UUID) -> Binding<DownloadGroup> {
        Binding(
            get: { groups.first { $0.id == id } ?? DownloadGroup() },
            set: { new in
                if let i = groups.firstIndex(where: { $0.id == id }) { groups[i] = new }
            })
    }

    private func add() {
        var group = DownloadGroup(name: uniqueName("New Group"))
        group.color = GroupColor.paletteColor(for: "\(groups.count)").hexString
        groups.append(group)
        selection = group.id
    }

    private func remove() {
        guard let id = selection else { return }
        groups.removeAll { $0.id == id }
        selection = groups.first?.id
    }

    private func uniqueName(_ base: String) -> String {
        var name = base
        var n = 2
        while groups.contains(where: { $0.name.caseInsensitiveCompare(name) == .orderedSame }) {
            name = "\(base) \(n)"
            n += 1
        }
        return name
    }

    private func save() {
        // Names identify groups on jobs: no blanks, no two the same.
        var seen = Set<String>()
        let cleaned = groups.map { group -> DownloadGroup in
            var group = group
            var name = group.name.trimmingCharacters(in: .whitespaces)
            if name.isEmpty { name = "New Group" }
            var candidate = name
            var n = 2
            while !seen.insert(candidate.lowercased()).inserted {
                candidate = "\(name) \(n)"
                n += 1
            }
            group.name = candidate
            return group
        }
        engine.updateGroups(cleaned)
        dismiss()
    }
}

private struct GroupEditor: View {
    @Binding var group: DownloadGroup
    var defaultFolder: URL

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Processing Options").font(.headline).fontWeight(.regular)
                Spacer()
                Text("Color:")
                ColorPicker("Color", selection: color, supportsOpacity: false).labelsHidden()
            }
            Divider()
            HStack {
                Toggle("Move Completed To:", isOn: Binding(
                    get: { group.moveCompletedTo != nil },
                    set: { group.moveCompletedTo = $0 ? defaultFolder : nil }))
                    .fixedSize()
                FolderRow(url: Binding(
                    get: { group.moveCompletedTo ?? defaultFolder },
                    set: { group.moveCompletedTo = $0 }), width: 150)
                    .disabled(group.moveCompletedTo == nil)
            }
            Toggle("Cleanup After Download", isOn: $group.cleanup)

            SectionTitle("Priority and scheduling").padding(.top, 10)
            HStack {
                Text("Download Priority")
                Picker("Download Priority", selection: $group.priority) {
                    ForEach(JobPriority.allCases.reversed(), id: \.self) { Text($0.label).tag($0) }
                }
                .labelsHidden()
                .fixedSize()
            }

            VStack(alignment: .leading, spacing: 4) {
                Toggle("Auto Assign Group to NZBs Matching:", isOn: $group.autoAssign)
                Divider()
            }
            .padding(.top, 10)
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 8, verticalSpacing: 8) {
                GridRow {
                    Text("Name includes:").gridColumnAlignment(.trailing)
                    TextField("Name includes", text: $group.nameIncludes, prompt: Text(#"TV or /S\d+E\d+/"#)).labelsHidden()
                }
                GridRow {
                    Text("Name excludes:")
                    TextField("Name excludes", text: $group.nameExcludes, prompt: Text("Optional")).labelsHidden()
                }
                GridRow {
                    Text("Size (MB):")
                    HStack {
                        Text("Min")
                        TextField("Minimum size", value: $group.minSizeMB, format: .number.grouping(.never), prompt: Text("None"))
                            .labelsHidden()
                        Text("Max").padding(.leading, 8)
                        TextField("Maximum size", value: $group.maxSizeMB, format: .number.grouping(.never), prompt: Text("None"))
                            .labelsHidden()
                    }
                }
            }
            .disabled(!group.autoAssign)
            Text("NZBs join the first group whose rules match when they are added. A group named by the NZB or the remote API always wins.")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var color: Binding<Color> {
        Binding(
            get: { Color(nsColor: group.color.flatMap(NSColor.init(hex:)) ?? GroupColor.paletteColor(for: group.name)) },
            set: { group.color = NSColor($0).hexString })
    }
}
