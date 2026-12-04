import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

private let minimumFrames = 30
private let minimumPanGestures = 12
private let initialZoomOutPresses = 26
private let zoomCycles = 100
private let requiredPanSamples = 20
private let requiredZoomSamples = 20

private struct PanGesture {
    let start: CGPoint
    let end: CGPoint
    let steps: Int
}

private struct InputPlan {
    let bounds: CGRect
    let focusPoint: CGPoint
    let panGestures: [PanGesture]
    let initialZoomOutPresses: Int
    let zoomCycles: Int

    var panMoveEventCount: Int {
        panGestures.reduce(0) { $0 + $1.steps }
    }

    var expectedZoomSamples: Int {
        initialZoomOutPresses + zoomCycles * 2
    }
}

private struct DriverOptions {
    var pid: pid_t?
    var windowID: Int?
    var trace: URL?
    var title = "Mindmap"
    var frames = 120
    var output: URL?
    var selfTest = false
}

private enum EventPermission {
    case granted
    case denied
}

private enum DriverFailure: Error, CustomStringConvertible {
    case invalidArguments(String)
    case permissionDenied
    case windowNotFound
    case eventCreationFailed
    case traceValidationFailed(String)

    var description: String {
        switch self {
        case let .invalidArguments(message):
            return message
        case .permissionDenied:
            return "Accessibility permission is required to post native input events"
        case .windowNotFound:
            return "could not locate a visible Kite Mindmap window"
        case .eventCreationFailed:
            return "CoreGraphics could not create an input event"
        case let .traceValidationFailed(message):
            return message
        }
    }
}

private let panDirections: [(CGFloat, CGFloat)] = [
    (1, 0),
    (0, 1),
    (-1, 0),
    (0, -1),
]

private func clamp(_ value: CGFloat, minimum: CGFloat, maximum: CGFloat) -> CGFloat {
    min(max(value, minimum), maximum)
}

private func makeInputPlan(bounds: CGRect, frames: Int) -> InputPlan {
    let safeFrames = max(minimumFrames, frames)
    let passCount = max(minimumPanGestures, safeFrames / 10)
    let stepsPerPass = max(8, safeFrames / passCount)
    let horizontalTravel = min(max(180, bounds.width * 0.28), 420)
    let verticalTravel = min(max(140, bounds.height * 0.22), 280)

    var gestures: [PanGesture] = []
    gestures.reserveCapacity(passCount)
    for index in 0..<passCount {
        let (directionX, directionY) = panDirections[index % panDirections.count]
        let startRatioX: CGFloat
        let startRatioY: CGFloat
        if directionX > 0 {
            startRatioX = 0.34
            startRatioY = 0.58
        } else if directionX < 0 {
            startRatioX = 0.66
            startRatioY = 0.58
        } else if directionY > 0 {
            startRatioX = 0.55
            startRatioY = 0.36
        } else {
            startRatioX = 0.55
            startRatioY = 0.70
        }

        let start = CGPoint(
            x: clamp(bounds.minX + bounds.width * startRatioX, minimum: bounds.minX + 80, maximum: bounds.maxX - 80),
            y: clamp(bounds.minY + bounds.height * startRatioY, minimum: bounds.minY + 100, maximum: bounds.maxY - 80)
        )
        let end = CGPoint(
            x: clamp(start.x + directionX * horizontalTravel, minimum: bounds.minX + 80, maximum: bounds.maxX - 80),
            y: clamp(start.y + directionY * verticalTravel, minimum: bounds.minY + 100, maximum: bounds.maxY - 80)
        )
        gestures.append(PanGesture(start: start, end: end, steps: stepsPerPass))
    }

    return InputPlan(
        bounds: bounds,
        focusPoint: CGPoint(
            x: bounds.minX + bounds.width * 0.55,
            y: bounds.minY + bounds.height * 0.68
        ),
        panGestures: gestures,
        initialZoomOutPresses: initialZoomOutPresses,
        zoomCycles: zoomCycles
    )
}

private func parseArguments() throws -> DriverOptions {
    var options = DriverOptions()
    var index = 1
    let arguments = CommandLine.arguments
    while index < arguments.count {
        let argument = arguments[index]
        switch argument {
        case "--pid":
            index += 1
            guard index < arguments.count, let value = Int32(arguments[index]), value > 0 else {
                throw DriverFailure.invalidArguments("--pid requires a positive process id")
            }
            options.pid = pid_t(value)
        case "--window-id":
            index += 1
            guard index < arguments.count, let value = Int(arguments[index]), value > 0 else {
                throw DriverFailure.invalidArguments("--window-id requires a positive window number")
            }
            options.windowID = value
        case "--trace":
            index += 1
            guard index < arguments.count else {
                throw DriverFailure.invalidArguments("--trace requires a path")
            }
            options.trace = URL(fileURLWithPath: arguments[index])
        case "--title":
            index += 1
            guard index < arguments.count else {
                throw DriverFailure.invalidArguments("--title requires a value")
            }
            options.title = arguments[index]
        case "--frames":
            index += 1
            guard index < arguments.count, let value = Int(arguments[index]), value >= minimumFrames else {
                throw DriverFailure.invalidArguments("--frames must be at least \(minimumFrames)")
            }
            options.frames = value
        case "--output":
            index += 1
            guard index < arguments.count else {
                throw DriverFailure.invalidArguments("--output requires a path")
            }
            options.output = URL(fileURLWithPath: arguments[index])
        case "--self-test":
            options.selfTest = true
        case "--help", "-h":
            print("""
            Usage: macos_mindmap_input_driver --pid PID --window-id NUMBER [options]

              --pid PID          Kite process id
              --window-id NUMBER Exact CGWindow number from the acceptance ready file
              --trace PATH       App trace file used to verify real pan/zoom frames
              --title TEXT       Fallback window-title filter (default: Mindmap)
              --frames N         Pan event target, at least 30 (default: 120)
              --output PATH      Write a JSON driver report
              --self-test        Validate the deterministic input plan without posting events

            Exit code 3 means Accessibility permission is unavailable and the caller should use manual input.
            """)
            exit(0)
        default:
            throw DriverFailure.invalidArguments("unknown argument: \(argument)")
        }
        index += 1
    }
    if !options.selfTest, options.pid == nil {
        throw DriverFailure.invalidArguments("--pid is required outside --self-test")
    }
    return options
}

private func eventPermission() -> EventPermission {
    CGPreflightPostEventAccess() ? .granted : .denied
}

private func locateWindow(pid: pid_t, windowID: Int?, title: String) throws -> (number: Int, bounds: CGRect) {
    guard let windows = CGWindowListCopyWindowInfo(
        [.optionOnScreenOnly, .excludeDesktopElements],
        kCGNullWindowID
    ) as? [[String: Any]] else {
        throw DriverFailure.windowNotFound
    }

    var fallback: (number: Int, bounds: CGRect)?
    for window in windows {
        guard let ownerPID = (window[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value,
              ownerPID == pid,
              let layer = (window[kCGWindowLayer as String] as? NSNumber)?.intValue,
              layer == 0,
              let alpha = (window[kCGWindowAlpha as String] as? NSNumber)?.doubleValue,
              alpha > 0,
              let number = (window[kCGWindowNumber as String] as? NSNumber)?.intValue,
              number > 0,
              let dictionary = window[kCGWindowBounds as String] as? [String: Any],
              let x = (dictionary["X"] as? NSNumber)?.doubleValue,
              let y = (dictionary["Y"] as? NSNumber)?.doubleValue,
              let width = (dictionary["Width"] as? NSNumber)?.doubleValue,
              let height = (dictionary["Height"] as? NSNumber)?.doubleValue,
              width >= 600,
              height >= 400 else {
            continue
        }

        let bounds = CGRect(x: x, y: y, width: width, height: height)
        if let windowID, number == windowID {
            return (number, bounds)
        }
        let windowTitle = window[kCGWindowName as String] as? String ?? ""
        if !title.isEmpty, windowTitle.localizedCaseInsensitiveContains(title) {
            return (number, bounds)
        }
        if fallback == nil || bounds.width * bounds.height > fallback!.bounds.width * fallback!.bounds.height {
            fallback = (number, bounds)
        }
    }
    if let fallback {
        return fallback
    }
    throw DriverFailure.windowNotFound
}

private func activateApplication(pid: pid_t) {
    NSRunningApplication(processIdentifier: pid)?.activate(options: [.activateAllWindows])
    let application = AXUIElementCreateApplication(pid)
    AXUIElementSetAttributeValue(
        application,
        kAXFrontmostAttribute as CFString,
        kCFBooleanTrue
    )
}

private func screenIsLocked() -> Bool {
    let session = CGSessionCopyCurrentDictionary() as? [String: Any]
    return (session?["CGSSessionScreenIsLocked"] as? NSNumber)?.boolValue ?? false
}

private func raiseApplicationWindow(pid: pid_t, titleFragment: String) {
    let application = AXUIElementCreateApplication(pid)
    var rawWindows: CFTypeRef?
    guard AXUIElementCopyAttributeValue(
        application,
        kAXWindowsAttribute as CFString,
        &rawWindows
    ) == .success,
        let windows = rawWindows as? [AXUIElement] else {
        return
    }
    for window in windows {
        var rawTitle: CFTypeRef?
        guard AXUIElementCopyAttributeValue(
            window,
            kAXTitleAttribute as CFString,
            &rawTitle
        ) == .success,
            let windowTitle = rawTitle as? String else {
            continue
        }
        if titleFragment.isEmpty || windowTitle.localizedCaseInsensitiveContains(titleFragment) {
            AXUIElementPerformAction(window, kAXRaiseAction as CFString)
            AXUIElementSetAttributeValue(
                window,
                kAXMainAttribute as CFString,
                kCFBooleanTrue
            )
            AXUIElementSetAttributeValue(
                window,
                kAXFocusedAttribute as CFString,
                kCFBooleanTrue
            )
            return
        }
    }
}

private func postMouse(_ type: CGEventType, at point: CGPoint, source: CGEventSource) throws {
    guard let event = CGEvent(
        mouseEventSource: source,
        mouseType: type,
        mouseCursorPosition: point,
        mouseButton: .left
    ) else {
        throw DriverFailure.eventCreationFailed
    }
    event.post(tap: .cghidEventTap)
}

private func postCommandKey(_ keyCode: CGKeyCode, pid: pid_t, source: CGEventSource) throws {
    for keyDown in [true, false] {
        guard let event = CGEvent(keyboardEventSource: source, virtualKey: keyCode, keyDown: keyDown) else {
            throw DriverFailure.eventCreationFailed
        }
        event.flags = [.maskCommand]
        event.postToPid(pid)
        Thread.sleep(forTimeInterval: 0.025)
    }
}

private func postClick(_ point: CGPoint, source: CGEventSource) throws {
    try postMouse(.mouseMoved, at: point, source: source)
    try postMouse(.leftMouseDown, at: point, source: source)
    Thread.sleep(forTimeInterval: 0.04)
    try postMouse(.leftMouseUp, at: point, source: source)
}

private func postPan(_ gesture: PanGesture, source: CGEventSource) throws {
    try postMouse(.mouseMoved, at: gesture.start, source: source)
    Thread.sleep(forTimeInterval: 0.04)
    try postMouse(.leftMouseDown, at: gesture.start, source: source)
    Thread.sleep(forTimeInterval: 0.06)
    for step in 1...gesture.steps {
        let progress = CGFloat(step) / CGFloat(gesture.steps)
        let point = CGPoint(
            x: gesture.start.x + (gesture.end.x - gesture.start.x) * progress,
            y: gesture.start.y + (gesture.end.y - gesture.start.y) * progress
        )
        try postMouse(.leftMouseDragged, at: point, source: source)
        Thread.sleep(forTimeInterval: 0.014)
    }
    try postMouse(.leftMouseUp, at: gesture.end, source: source)
    Thread.sleep(forTimeInterval: 0.12)
}

private func writeReport(_ report: [String: Any], to output: URL?) throws {
    let data = try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
    if let output {
        try FileManager.default.createDirectory(
            at: output.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        try data.write(to: output, options: .atomic)
    }
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data([0x0A]))
}

private struct TraceSummary {
    var ready = false
    var frameCount = 0
    var panSamples = 0
    var zoomSamples = 0
    var renderedNodesPeak = 0
}

private func summarizeTrace(_ url: URL?) -> TraceSummary {
    var summary = TraceSummary()
    guard let url, let contents = try? String(contentsOf: url, encoding: .utf8) else {
        return summary
    }
    for line in contents.split(separator: "\n") {
        guard let data = line.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data),
              let event = object as? [String: Any],
              let name = event["event"] as? String else { continue }
        switch name {
        case "mindmap_ready":
            summary.ready = true
        case "mindmap_frame":
            summary.frameCount += 1
            switch event["interaction"] as? String {
            case "pan": summary.panSamples += 1
            case "zoom": summary.zoomSamples += 1
            default: break
            }
            if let nodes = event["rendered_nodes"] as? NSNumber {
                summary.renderedNodesPeak = max(summary.renderedNodesPeak, nodes.intValue)
            }
        default:
            break
        }
    }
    return summary
}

private func validateTrace(_ summary: TraceSummary, path: URL?, pid: pid_t) throws {
    let applicationActive = NSRunningApplication(processIdentifier: pid)?.isActive ?? false
    let lockState = "application_active=\(applicationActive), screen_locked=\(screenIsLocked())"
    guard summary.ready else {
        throw DriverFailure.traceValidationFailed(
            "trace is missing mindmap_ready: \(path?.path ?? "none"); \(lockState)"
        )
    }
    guard summary.panSamples >= requiredPanSamples else {
        throw DriverFailure.traceValidationFailed(
            "native pan produced \(summary.panSamples) samples; at least \(requiredPanSamples) are required; \(lockState)"
        )
    }
    guard summary.zoomSamples >= requiredZoomSamples else {
        throw DriverFailure.traceValidationFailed(
            "native zoom produced \(summary.zoomSamples) samples; at least \(requiredZoomSamples) are required; \(lockState)"
        )
    }
}

private func runSelfTest(options: DriverOptions) throws -> Never {
    let plan = makeInputPlan(bounds: CGRect(x: 100, y: 80, width: 1_400, height: 900), frames: options.frames)
    precondition(plan.panGestures.count >= minimumPanGestures)
    precondition(plan.panMoveEventCount >= options.frames)
    precondition(plan.expectedZoomSamples >= requiredZoomSamples)
    for gesture in plan.panGestures {
        precondition(plan.bounds.contains(gesture.start))
        precondition(plan.bounds.contains(gesture.end))
    }
    try writeReport(
        [
            "schema_version": 1,
            "status": "self-test-passed",
            "pan_gestures": plan.panGestures.count,
            "pan_move_events": plan.panMoveEventCount,
            "expected_zoom_samples": plan.expectedZoomSamples,
            "required_pan_samples": requiredPanSamples,
            "required_zoom_samples": requiredZoomSamples,
        ],
        to: options.output
    )
    exit(0)
}

private func runNativeDriver(options: DriverOptions) throws {
    guard let pid = options.pid else {
        throw DriverFailure.invalidArguments("--pid is required")
    }
    guard eventPermission() == .granted else {
        throw DriverFailure.permissionDenied
    }

    let window = try locateWindow(pid: pid, windowID: options.windowID, title: options.title)
    let plan = makeInputPlan(bounds: window.bounds, frames: options.frames)
    guard let eventSource = CGEventSource(stateID: .hidSystemState) else {
        throw DriverFailure.eventCreationFailed
    }

    activateApplication(pid: pid)
    Thread.sleep(forTimeInterval: 0.2)
    raiseApplicationWindow(pid: pid, titleFragment: options.title)
    Thread.sleep(forTimeInterval: 0.6)
    try postClick(plan.focusPoint, source: eventSource)
    Thread.sleep(forTimeInterval: 0.3)

    // Reset to 100%, zoom out to the supported minimum, then pan the dense scene.
    try postCommandKey(29, pid: pid, source: eventSource)
    Thread.sleep(forTimeInterval: 0.08)
    for _ in 0..<plan.initialZoomOutPresses {
        try postCommandKey(27, pid: pid, source: eventSource)
    }
    Thread.sleep(forTimeInterval: 0.2)

    for gesture in plan.panGestures {
        try postPan(gesture, source: eventSource)
    }

    // Alternate in/out around the minimum. Each press changes zoom and emits one
    // native Canvas frame sample, instead of repeating no-op input at the bound.
    for _ in 0..<plan.zoomCycles {
        try postCommandKey(24, pid: pid, source: eventSource)
        try postCommandKey(27, pid: pid, source: eventSource)
    }
    Thread.sleep(forTimeInterval: 0.8)
    let trace = summarizeTrace(options.trace)
    try validateTrace(trace, path: options.trace, pid: pid)

    try writeReport(
        [
            "schema_version": 1,
            "status": "completed",
            "mode": "native-cgevent",
            "pid": Int(pid),
            "window_id": window.number,
            "window_bounds": [
                "x": window.bounds.minX,
                "y": window.bounds.minY,
                "width": window.bounds.width,
                "height": window.bounds.height,
            ],
            "frames_requested": options.frames,
            "pan_gestures": plan.panGestures.count,
            "pan_move_events": plan.panMoveEventCount,
            "zoom_key_presses": plan.initialZoomOutPresses + plan.zoomCycles * 2,
            "expected_zoom_samples": plan.expectedZoomSamples,
            "trace": options.trace?.path ?? "",
            "trace_ready": trace.ready,
            "trace_frame_count": trace.frameCount,
            "trace_pan_samples": trace.panSamples,
            "trace_zoom_samples": trace.zoomSamples,
            "trace_rendered_nodes_peak": trace.renderedNodesPeak,
            "accessibility_permission": "granted",
            "application_active": NSRunningApplication(processIdentifier: pid)?.isActive ?? false,
            "screen_locked": screenIsLocked(),
            "trace_validation": "deferred-to-mindmap_ui_macos.sh",
        ],
        to: options.output
    )
}

var requestedOutput: URL?
do {
    let options = try parseArguments()
    requestedOutput = options.output
    if options.selfTest {
        try runSelfTest(options: options)
    }
    try runNativeDriver(options: options)
} catch DriverFailure.permissionDenied {
    let report: [String: Any] = [
        "schema_version": 1,
        "status": "manual-required",
        "mode": "native-cgevent",
        "reason": DriverFailure.permissionDenied.description,
        "accessibility_permission": "denied",
    ]
    try? writeReport(report, to: requestedOutput)
    fputs("\(DriverFailure.permissionDenied.description)\n", stderr)
    exit(3)
} catch let failure as DriverFailure {
    let report: [String: Any] = [
        "schema_version": 1,
        "status": "failed",
        "mode": "native-cgevent",
        "reason": failure.description,
        "accessibility_permission": "granted",
        "screen_locked": screenIsLocked(),
    ]
    try? writeReport(report, to: requestedOutput)
    fputs("macOS Mindmap input driver failed: \(failure.description)\n", stderr)
    exit(2)
} catch {
    let report: [String: Any] = [
        "schema_version": 1,
        "status": "failed",
        "mode": "native-cgevent",
        "reason": String(describing: error),
    ]
    try? writeReport(report, to: requestedOutput)
    fputs("macOS Mindmap input driver failed: \(error)\n", stderr)
    exit(2)
}
