import CoreGraphics
import Foundation

let ownerFilter = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : ""
let titleFilter = CommandLine.arguments.count > 2 ? CommandLine.arguments[2] : ""

guard let windows = CGWindowListCopyWindowInfo(
    [.optionOnScreenOnly, .excludeDesktopElements],
    kCGNullWindowID
) as? [[String: Any]] else {
    fputs("could not enumerate macOS windows\n", stderr)
    exit(1)
}

var rows: [[String: Any]] = []
for window in windows {
    let owner = window[kCGWindowOwnerName as String] as? String ?? ""
    let title = window[kCGWindowName as String] as? String ?? ""
    let layer = window[kCGWindowLayer as String] as? Int ?? -1
    let alpha = window[kCGWindowAlpha as String] as? Double ?? 0
    let number = window[kCGWindowNumber as String] as? Int ?? 0
    let pid = window[kCGWindowOwnerPID as String] as? Int ?? 0
    let boundsDictionary = window[kCGWindowBounds as String] as? [String: Any] ?? [:]
    let width = (boundsDictionary["Width"] as? NSNumber)?.doubleValue ?? 0
    let height = (boundsDictionary["Height"] as? NSNumber)?.doubleValue ?? 0
    guard number != 0,
          layer == 0,
          alpha > 0,
          width >= 600,
          height >= 400,
          owner.localizedCaseInsensitiveContains(ownerFilter),
          titleFilter.isEmpty || title.localizedCaseInsensitiveContains(titleFilter) else {
        continue
    }
    rows.append([
        "window_number": number,
        "owner_pid": pid,
        "owner": owner,
        "title": title,
        "width": width,
        "height": height,
    ])
}
rows.sort {
    (($0["width"] as? Double ?? 0) * ($0["height"] as? Double ?? 0))
        > (($1["width"] as? Double ?? 0) * ($1["height"] as? Double ?? 0))
}
let data = try JSONSerialization.data(withJSONObject: rows, options: [.sortedKeys])
FileHandle.standardOutput.write(data)
FileHandle.standardOutput.write(Data("\n".utf8))
