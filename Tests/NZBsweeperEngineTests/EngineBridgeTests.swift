import Foundation
import Testing
@testable import NZBsweeperEngine

/// The SwiftUI app's bridge to the Rust engine. The engine itself is tested in Rust (`cargo test`).
@MainActor
@Suite struct EngineBridgeTests {
    func makeEngine() throws -> (Engine, URL) {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("nzbsweeper-bridge-\(UUID().uuidString.prefix(8))", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let engine = Engine(supportDirectory: root.appendingPathComponent("support"))
        engine.settings.downloadFolder = root.appendingPathComponent("incomplete")
        engine.settings.completedFolder = root.appendingPathComponent("complete")
        return (engine, root)
    }

    let nzb = Data("""
        <nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
        <file poster="p" date="1700000000" subject="&quot;a.rar&quot; yEnc"><groups><group>a.b</group></groups>
        <segments><segment bytes="1000" number="1">a1@test</segment><segment bytes="1000" number="2">a2@test</segment></segments></file>
        <file poster="p" date="1700000000" subject="&quot;a.par2&quot; yEnc"><groups><group>a.b</group></groups>
        <segments><segment bytes="100" number="1">i1@test</segment></segments></file>
        <file poster="p" date="1700000000" subject="&quot;a.vol0+1.par2&quot; yEnc"><groups><group>a.b</group></groups>
        <segments><segment bytes="500" number="1">v1@test</segment></segments></file>
        </nzb>
        """.utf8)

    @Test func settingsRoundTripThroughTheEngine() throws {
        let (engine, root) = try makeEngine()
        engine.settings.speedLimitKB = 1234
        engine.settings.scheduler.weekdays = [2, 3]
        var group = DownloadGroup(name: "TV")
        group.moveCompletedTo = root.appendingPathComponent("tv shows", isDirectory: true)
        engine.settings.groups = [group]

        // A second engine on the same folder reads what the first one saved.
        let reopened = Engine(supportDirectory: root.appendingPathComponent("support"))
        #expect(reopened.settings.speedLimitKB == 1234)
        #expect(reopened.settings.scheduler.weekdays == [2, 3])
        #expect(reopened.settings.groups.first?.name == "TV")
        #expect(reopened.settings.groups.first?.moveCompletedTo?.path == group.moveCompletedTo?.path)
        #expect(reopened.settings.downloadFolder.path == engine.settings.downloadFolder.path)
    }

    @Test func addedJobsShowUpWithTheirFiles() throws {
        let (engine, _) = try makeEngine()
        let id = try #require(try engine.add(nzbData: nzb, fileName: "Some.Show.S01E02.nzb"))
        let job = try #require(engine.jobs.first)
        #expect(job.id == id)
        #expect(job.title == "Some Show S01E02")
        #expect(job.state == .queued)
        #expect(job.fileCount == 3)
        #expect(job.hasSkippedPar2) // smart downloading holds the recovery volume back
        let files = engine.files(of: job)
        // The PAR2 index comes first so verification can start early.
        #expect(files.map(\.name) == ["a.par2", "a.rar", "a.vol0+1.par2"])
        #expect(files[2].isSkipped)

        engine.pause(job)
        #expect(engine.jobs.first?.isPaused == true)
        engine.setCategory("TV", for: job)
        #expect(engine.categories == ["TV"])
        engine.remove(job, deleteFiles: true)
        #expect(engine.jobs.isEmpty)
    }

    @Test func invalidNZBsReportAMessage() throws {
        let (engine, _) = try makeEngine()
        #expect { try engine.add(nzbData: Data("<html/>".utf8), fileName: "x.nzb") } throws: { error in
            error.localizedDescription.contains("Invalid NZB")
        }
    }
}
