import Foundation

@main
struct KiteCaptureOutputLifecycleSmoke {
    static func main() {
        let directory = URL(fileURLWithPath: "/tmp/KiteCaptureOutputLifecycleSmoke", isDirectory: true)
        let fixedDate = Date(timeIntervalSince1970: 1_700_000_000)
        let firstID = UUID(uuidString: "11111111-1111-1111-1111-111111111111")!
        let secondID = UUID(uuidString: "22222222-2222-2222-2222-222222222222")!
        let png = KiteCaptureTemporaryArtifact.fileURL(
            prefix: "Screenshot",
            fileExtension: ".png",
            directory: directory,
            now: fixedDate,
            id: firstID
        )
        let txt = KiteCaptureTemporaryArtifact.fileURL(
            prefix: "OCR",
            fileExtension: "txt",
            directory: directory,
            now: fixedDate,
            id: secondID
        )
        expect(png.pathExtension == "png", "image drag artifact must have a real png extension")
        expect(txt.pathExtension == "txt", "OCR drag artifact must have a real txt extension")
        expect(png != txt, "temporary drag file names must be unique")
        expect(png.deletingLastPathComponent() == directory, "drag artifact must stay in the requested directory")

        let active = KiteCaptureCloseCancellationPlan(
            longOperationID: "long-1",
            longIsActive: true,
            longCanCancel: true,
            gifOperationID: "gif-1",
            gifIsActive: true,
            gifCanCancel: true
        )
        expect(active.longOperationID == "long-1", "active long capture must be cancelled on close")
        expect(active.gifOperationID == "gif-1", "active GIF recording must be cancelled on close")

        let terminal = KiteCaptureCloseCancellationPlan(
            longOperationID: "long-1",
            longIsActive: false,
            longCanCancel: true,
            gifOperationID: "gif-1",
            gifIsActive: false,
            gifCanCancel: true
        )
        expect(terminal.isEmpty, "terminal operations must not be cancelled again")

        let nonCancellable = KiteCaptureCloseCancellationPlan(
            longOperationID: "long-1",
            longIsActive: true,
            longCanCancel: false,
            gifOperationID: "gif-1",
            gifIsActive: true,
            gifCanCancel: false
        )
        expect(nonCancellable.isEmpty, "non-cancellable operations must not fabricate cancellation work")

        print("Kite capture output lifecycle smoke passed")
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        guard condition() else {
            FileHandle.standardError.write(Data("Kite capture output lifecycle smoke failed: \(message)\n".utf8))
            exit(1)
        }
    }
}
