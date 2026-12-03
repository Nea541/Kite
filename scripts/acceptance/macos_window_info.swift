import CoreGraphics
import Foundation

guard CommandLine.arguments.count == 2,
      let pid = Int32(CommandLine.arguments[1]) else {
    FileHandle.standardError.write(Data("usage: macos_window_info PID\n".utf8))
    exit(2)
}

let rows = CGWindowListCopyWindowInfo(.optionAll, kCGNullWindowID)
    as? [[String: Any]] ?? []
let result: [[String: Any]] = rows.compactMap { row in
    guard let ownerPid = (row[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value,
          ownerPid == pid else {
        return nil
    }
    let boundsValue = row[kCGWindowBounds as String] as? [String: Any] ?? [:]
    let bounds: [String: Double] = [
        "X": (boundsValue["X"] as? NSNumber)?.doubleValue ?? 0,
        "Y": (boundsValue["Y"] as? NSNumber)?.doubleValue ?? 0,
        "Width": (boundsValue["Width"] as? NSNumber)?.doubleValue ?? 0,
        "Height": (boundsValue["Height"] as? NSNumber)?.doubleValue ?? 0,
    ]
    return [
        "window_id": (row[kCGWindowNumber as String] as? NSNumber)?.intValue ?? 0,
        "owner_pid": Int(ownerPid),
        "owner_name": row[kCGWindowOwnerName as String] as? String ?? "",
        "title": row[kCGWindowName as String] as? String ?? "",
        "layer": (row[kCGWindowLayer as String] as? NSNumber)?.intValue ?? -1,
        "onscreen": (row[kCGWindowIsOnscreen as String] as? NSNumber)?.intValue == 1,
        "bounds": bounds,
    ]
}

do {
    let data = try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data("\n".utf8))
} catch {
    FileHandle.standardError.write(Data("could not encode window metadata: \(error)\n".utf8))
    exit(1)
}
