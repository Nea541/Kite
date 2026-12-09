import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

struct Arguments {
    let pid: pid_t
    let titlePrefix: String
    let relativeX: CGFloat
    let relativeY: CGFloat
    let elementPrefix: String
    let hoverMilliseconds: useconds_t
}

func stringAttribute(_ element: AXUIElement, _ name: String) -> String? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else {
        return nil
    }
    return value as? String
}

func pointAttribute(_ element: AXUIElement, _ name: String) -> CGPoint? {
    guard let value = attributeValue(element, name), CFGetTypeID(value) == AXValueGetTypeID() else {
        return nil
    }
    var point = CGPoint.zero
    guard AXValueGetValue(value as! AXValue, .cgPoint, &point) else { return nil }
    return point
}

func sizeAttribute(_ element: AXUIElement, _ name: String) -> CGSize? {
    guard let value = attributeValue(element, name), CFGetTypeID(value) == AXValueGetTypeID() else {
        return nil
    }
    var size = CGSize.zero
    guard AXValueGetValue(value as! AXValue, .cgSize, &size) else { return nil }
    return size
}

func attributeValue(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else {
        return nil
    }
    return value
}

func parseArguments() -> Arguments {
    let values = CommandLine.arguments
    guard values.count == 7,
          let pid = pid_t(values[1]),
          let relativeX = Double(values[3]),
          let relativeY = Double(values[4]),
          let hover = UInt32(values[6]) else {
        fputs("usage: macos_runtime_click PID TITLE_PREFIX REL_X REL_Y ELEMENT_PREFIX HOVER_MS\n", stderr)
        exit(2)
    }
    return Arguments(
        pid: pid,
        titlePrefix: values[2],
        relativeX: CGFloat(relativeX),
        relativeY: CGFloat(relativeY),
        elementPrefix: values[5],
        hoverMilliseconds: hover * 1_000
    )
}

let arguments = parseArguments()
let windows = CGWindowListCopyWindowInfo(
    [.optionOnScreenOnly, .excludeDesktopElements],
    kCGNullWindowID
) as? [[String: Any]] ?? []
let windowInfo = windows.first { info in
    guard (info[kCGWindowOwnerPID as String] as? pid_t) == arguments.pid,
          let title = info[kCGWindowName as String] as? String else {
        return false
    }
    return title.hasPrefix(arguments.titlePrefix)
}
guard let windowInfo,
      let boundsDictionary = windowInfo[kCGWindowBounds as String] as? NSDictionary,
      let bounds = CGRect(dictionaryRepresentation: boundsDictionary as CFDictionary) else {
    fputs("runtime click: window not found\n", stderr)
    exit(3)
}

var point = CGPoint(
    x: bounds.minX + arguments.relativeX,
    y: bounds.minY + arguments.relativeY
)
let system = AXUIElementCreateSystemWide()
var matched = false
func hitTest(_ candidate: CGPoint) -> Bool {
    var element: AXUIElement?
    guard AXUIElementCopyElementAtPosition(
        system,
        Float(candidate.x),
        Float(candidate.y),
        &element
    ) == .success, let element else {
        return false
    }
    let description = stringAttribute(element, kAXDescriptionAttribute) ?? ""
    guard description.hasPrefix(arguments.elementPrefix) else { return false }
    let elementPoint = pointAttribute(element, kAXPositionAttribute)
    let elementSize = sizeAttribute(element, kAXSizeAttribute)
    if let elementPoint, let elementSize {
        point = CGPoint(
            x: elementPoint.x + elementSize.width / 2,
            y: elementPoint.y + elementSize.height / 2
        )
    }
    return true
}

if !hitTest(point) {
    let xs = stride(from: -100.0, through: 100.0, by: 4.0)
    let ys = stride(from: -40.0, through: 40.0, by: 4.0)
    scan: for dy in ys {
        for dx in xs {
            let candidate = CGPoint(x: point.x + dx, y: point.y + dy)
            if hitTest(candidate) {
                matched = true
                break scan
            }
        }
    }
} else {
    matched = true
}

NSRunningApplication(processIdentifier: arguments.pid)?.activate(options: [.activateAllWindows])
usleep(120_000)
CGEvent(
    mouseEventSource: nil,
    mouseType: .mouseMoved,
    mouseCursorPosition: point,
    mouseButton: .left
)?.post(tap: .cghidEventTap)
usleep(arguments.hoverMilliseconds)
let clickedAt = Int64(Date().timeIntervalSince1970 * 1_000)
CGEvent(
    mouseEventSource: nil,
    mouseType: .leftMouseDown,
    mouseCursorPosition: point,
    mouseButton: .left
)?.post(tap: .cghidEventTap)
usleep(10_000)
CGEvent(
    mouseEventSource: nil,
    mouseType: .leftMouseUp,
    mouseCursorPosition: point,
    mouseButton: .left
)?.post(tap: .cghidEventTap)
print("{\"clicked_at_unix_ms\":\(clickedAt),\"matched\":\(matched),\"x\":\(point.x),\"y\":\(point.y)}")
