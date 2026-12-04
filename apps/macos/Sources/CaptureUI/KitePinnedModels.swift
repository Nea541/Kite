import Foundation

enum KitePinnedImageStatus: String, Codable, Equatable {
    case open
    case closed
}

/// A snapshot of Core-owned `pin.inspect` state. UI windows may hold this value
/// for rendering, but all create/update/restore/close mutations go to
/// `pin.session` and every restored value comes back from Core.
struct KitePinnedImageSession: Codable, Identifiable {
    let sessionId: String
    let asset: KiteCaptureAsset
    let document: KiteAnnotationDocument?
    let status: KitePinnedImageStatus
    let x: Double
    let y: Double
    let width: Double
    let height: Double
    let opacity: Double
    let layer: Int32
    let createdAtUnixMs: UInt64
    let closedAtUnixMs: UInt64?

    var id: String { sessionId }
}

struct KitePinnedSessionListPayload: Codable {
    let sessions: [KitePinnedImageSession]
}

struct KitePinnedSessionMutationPayload: Codable {
    let session: KitePinnedImageSession
    let changed: Bool
}
