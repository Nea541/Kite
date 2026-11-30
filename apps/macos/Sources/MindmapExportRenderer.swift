import AppKit
import Foundation

enum MindmapExportFormat {
    case png
    case svg
}

enum MindmapExportConnector {
    case curved
    case straight
    case elbow
    case roundedElbow
}

enum MindmapExportStrokePattern {
    case solid
    case dash
    case dot
    case dashDot

    static func from(_ value: String?) -> MindmapExportStrokePattern {
        switch value?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "dash", "dashed": return .dash
        case "dot", "dotted": return .dot
        case "dash-dot", "dashdot": return .dashDot
        default: return .solid
        }
    }

    var svgDashArray: String? {
        switch self {
        case .solid: return nil
        case .dash: return "8 5"
        case .dot: return "2 4"
        case .dashDot: return "8 4 2 4"
        }
    }

    var appKitDash: [CGFloat] {
        switch self {
        case .solid: return []
        case .dash: return [8, 5]
        case .dot: return [2, 4]
        case .dashDot: return [8, 4, 2, 4]
        }
    }
}

final class MindmapExportCancellationToken: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    func cancel() {
        lock.lock()
        cancelled = true
        lock.unlock()
    }
}

struct MindmapExportNode {
    let id: String
    let parentID: String?
    let title: String
    let rect: CGRect
    let fillHex: String
    let borderHex: String
    let textHex: String
    let accentHex: String?
    let fontFamily: String?
    let fontSize: CGFloat
    let fontWeight: String?
    let italic: Bool
    let underline: Bool
    let strike: Bool
    let alignment: String?
    let borderWidth: CGFloat
    let cornerRadius: CGFloat
    let isRoot: Bool
    let isComplete: Bool
    let markerLabels: [String]
    let contentBadges: [String]
}

struct MindmapExportSnapshot {
    let documentTitle: String
    let sheetTitle: String
    let nodes: [MindmapExportNode]
    let order: [String]
    let bounds: CGRect
    let connector: MindmapExportConnector
    let connectorRadius: CGFloat
    let connectorColorHex: String?
    let connectorWidth: CGFloat
    let connectorPattern: MindmapExportStrokePattern

    var nodeByID: [String: MindmapExportNode] {
        Dictionary(uniqueKeysWithValues: nodes.map { ($0.id, $0) })
    }
}

enum MindmapExportRenderer {
    static func pngData(
        snapshot: MindmapExportSnapshot,
        scale: CGFloat = 2,
        cancellation: MindmapExportCancellationToken? = nil,
        progress: ((Double) -> Void)? = nil
    ) -> Data? {
        guard cancellation?.isCancelled != true else { return nil }
        let padding: CGFloat = 56
        let width = max(320, snapshot.bounds.width + padding * 2)
        let height = max(240, snapshot.bounds.height + padding * 2)
        let resolvedScale = max(1, min(4, scale))
        let pixelWidth = Int(ceil(width * resolvedScale))
        let pixelHeight = Int(ceil(height * resolvedScale))
        guard pixelWidth * pixelHeight <= 80_000_000,
              let bitmap = NSBitmapImageRep(
                  bitmapDataPlanes: nil,
                  pixelsWide: pixelWidth,
                  pixelsHigh: pixelHeight,
                  bitsPerSample: 8,
                  samplesPerPixel: 4,
                  hasAlpha: true,
                  isPlanar: false,
                  colorSpaceName: .deviceRGB,
                  bytesPerRow: 0,
                  bitsPerPixel: 0
              ),
              let context = NSGraphicsContext(bitmapImageRep: bitmap) else {
            return nil
        }

        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = context
        context.cgContext.scaleBy(x: resolvedScale, y: resolvedScale)

        NSColor(calibratedRed: 0.92, green: 0.91, blue: 0.875, alpha: 1).setFill()
        NSBezierPath(rect: NSRect(x: 0, y: 0, width: width, height: height)).fill()

        let byID = snapshot.nodeByID
        for (index, id) in snapshot.order.enumerated() {
            guard cancellation?.isCancelled != true else { return nil }
            guard let child = byID[id], let parentID = child.parentID, let parent = byID[parentID] else {
                continue
            }
            drawConnector(parent: parent, child: child, snapshot: snapshot, canvasHeight: height)
            report(progress, completed: index + 1, total: snapshot.order.count, range: 0.05...0.45)
        }
        for (index, id) in snapshot.order.enumerated() {
            guard cancellation?.isCancelled != true else { return nil }
            guard let node = byID[id] else { continue }
            drawNode(node, snapshot: snapshot, canvasHeight: height)
            report(progress, completed: index + 1, total: snapshot.order.count, range: 0.45...0.95)
        }

        context.flushGraphics()
        guard cancellation?.isCancelled != true else { return nil }
        guard let data = bitmap.representation(using: .png, properties: [:]) else { return nil }
        progress?(1)
        return data
    }

    static func svgData(
        snapshot: MindmapExportSnapshot,
        cancellation: MindmapExportCancellationToken? = nil,
        progress: ((Double) -> Void)? = nil
    ) -> Data? {
        guard cancellation?.isCancelled != true else { return nil }
        let padding: CGFloat = 56
        let width = max(320, snapshot.bounds.width + padding * 2)
        let height = max(240, snapshot.bounds.height + padding * 2)
        let byID = snapshot.nodeByID
        var output = """
        <?xml version="1.0" encoding="UTF-8"?>
        <svg xmlns="http://www.w3.org/2000/svg" width="\(number(width))" height="\(number(height))" viewBox="0 0 \(number(width)) \(number(height))">
          <title>\(escape(snapshot.documentTitle)) — \(escape(snapshot.sheetTitle))</title>
          <rect width="100%" height="100%" fill="#ebe8df"/>
          <g transform="translate(\(number(padding - snapshot.bounds.minX)) \(number(padding - snapshot.bounds.minY)))">

        """

        for (index, id) in snapshot.order.enumerated() {
            guard cancellation?.isCancelled != true else { return nil }
            guard let child = byID[id], let parentID = child.parentID, let parent = byID[parentID] else {
                continue
            }
            let color = snapshot.connectorColorHex ?? child.accentHex ?? "#3D3E3C"
            let opacity = child.isComplete ? "0.28" : "0.58"
            let dash = snapshot.connectorPattern.svgDashArray.map { " stroke-dasharray=\"\($0)\"" } ?? ""
            output += "    <path d=\"\(svgConnectorPath(parent: parent, child: child, snapshot: snapshot))\" fill=\"none\" stroke=\"\(escape(color))\" stroke-opacity=\"\(opacity)\" stroke-width=\"\(number(max(0.5, min(12, snapshot.connectorWidth))))\"\(dash)/>\n"
            report(progress, completed: index + 1, total: snapshot.order.count, range: 0.05...0.45)
        }

        for (index, id) in snapshot.order.enumerated() {
            guard cancellation?.isCancelled != true else { return nil }
            guard let node = byID[id] else { continue }
            let rect = node.rect
            let fillOpacity = node.isComplete ? "0.68" : "1"
            let borderOpacity = node.isComplete ? "0.55" : "0.90"
            let textOpacity = node.isComplete ? "0.58" : "1"
            let strokeWidth = max(0.6, min(8, node.borderWidth))
            output += "    <rect x=\"\(number(rect.minX))\" y=\"\(number(rect.minY))\" width=\"\(number(rect.width))\" height=\"\(number(rect.height))\" rx=\"\(number(node.cornerRadius))\" fill=\"\(escape(node.fillHex))\" fill-opacity=\"\(fillOpacity)\" stroke=\"\(escape(node.borderHex))\" stroke-opacity=\"\(borderOpacity)\" stroke-width=\"\(number(strokeWidth))\"/>\n"
            let lines = node.title.components(separatedBy: "\n")
            let lineHeight = max(13, node.fontSize * 1.25)
            let firstY = rect.minY + max(18, (rect.height - CGFloat(lines.count - 1) * lineHeight) / 2 + node.fontSize * 0.35)
            let anchor = svgTextAnchor(node.alignment)
            let textX = svgTextX(rect: rect, alignment: node.alignment)
            let decoration = svgTextDecoration(node)
            let fontFamily = escape(node.fontFamily ?? "Avenir Next, Helvetica Neue, sans-serif")
            let fontWeight = svgFontWeight(node.fontWeight, isRoot: node.isRoot)
            let fontStyle = node.italic ? "italic" : "normal"
            for (lineIndex, line) in lines.enumerated() {
                let y = firstY + CGFloat(lineIndex) * lineHeight
                output += "    <text x=\"\(number(textX))\" y=\"\(number(y))\" fill=\"\(escape(node.textHex))\" fill-opacity=\"\(textOpacity)\" font-family=\"\(fontFamily)\" font-size=\"\(number(node.fontSize))\" font-weight=\"\(fontWeight)\" font-style=\"\(fontStyle)\" text-anchor=\"\(anchor)\"\(decoration)>\(escape(line))</text>\n"
            }
            let badges = node.markerLabels + node.contentBadges
            if !badges.isEmpty {
                output += "    <text x=\"\(number(rect.maxX - 9))\" y=\"\(number(rect.minY + 13))\" text-anchor=\"end\" fill=\"\(escape(node.textHex))\" fill-opacity=\"0.62\" font-family=\"Menlo, monospace\" font-size=\"8\">\(escape(badges.joined(separator: "  ")))</text>\n"
            }
            report(progress, completed: index + 1, total: snapshot.order.count, range: 0.45...0.95)
        }

        output += """
          </g>
        </svg>
        """
        guard cancellation?.isCancelled != true else { return nil }
        progress?(1)
        return Data(output.utf8)
    }

    private static func drawConnector(
        parent: MindmapExportNode,
        child: MindmapExportNode,
        snapshot: MindmapExportSnapshot,
        canvasHeight: CGFloat
    ) {
        let rawStart: CGPoint
        let rawEnd: CGPoint
        let vertical = parent.rect.midX == child.rect.midX && child.rect.minY >= parent.rect.maxY - 1
        if vertical {
            rawStart = CGPoint(x: parent.rect.midX, y: parent.rect.maxY)
            rawEnd = CGPoint(x: child.rect.midX, y: child.rect.minY)
        } else if child.rect.midX >= parent.rect.midX {
            rawStart = CGPoint(x: parent.rect.maxX, y: parent.rect.midY)
            rawEnd = CGPoint(x: child.rect.minX, y: child.rect.midY)
        } else {
            rawStart = CGPoint(x: parent.rect.minX, y: parent.rect.midY)
            rawEnd = CGPoint(x: child.rect.maxX, y: child.rect.midY)
        }
        let start = flip(rawStart, snapshot: snapshot, canvasHeight: canvasHeight)
        let end = flip(rawEnd, snapshot: snapshot, canvasHeight: canvasHeight)
        let path = NSBezierPath()
        path.move(to: start)
        appendPath(
            path,
            start: start,
            end: end,
            vertical: vertical,
            connector: snapshot.connector,
            radius: snapshot.connectorRadius
        )
        let strokeColor = snapshot.connectorColorHex.flatMap(NSColor.init(hex:))
            ?? child.accentHex.flatMap(NSColor.init(hex:))
            ?? NSColor(calibratedWhite: 0.23, alpha: 1)
        strokeColor.withAlphaComponent(child.isComplete ? 0.28 : 0.58).setStroke()
        path.lineWidth = max(0.5, min(12, snapshot.connectorWidth))
        path.setLineDash(snapshot.connectorPattern.appKitDash, count: snapshot.connectorPattern.appKitDash.count, phase: 0)
        path.stroke()
    }

    private static func drawNode(
        _ node: MindmapExportNode,
        snapshot: MindmapExportSnapshot,
        canvasHeight: CGFloat
    ) {
        let rect = flip(node.rect, snapshot: snapshot, canvasHeight: canvasHeight)
        let path = NSBezierPath(roundedRect: rect, xRadius: node.cornerRadius, yRadius: node.cornerRadius)
        color(node.fillHex, fallback: NSColor(calibratedWhite: 0.98, alpha: 1))
            .withAlphaComponent(node.isComplete ? 0.68 : 1)
            .setFill()
        path.fill()

        if node.borderWidth > 0 {
            color(node.borderHex, fallback: NSColor(calibratedWhite: 0.15, alpha: 0.28))
                .withAlphaComponent(node.isComplete ? 0.55 : 0.90)
                .setStroke()
            path.lineWidth = max(0.6, min(8, node.borderWidth))
            path.stroke()
        }

        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = nsAlignment(node.alignment)
        paragraph.lineBreakMode = .byTruncatingTail
        paragraph.lineSpacing = 2
        var attributes: [NSAttributedString.Key: Any] = [
            .font: nsFont(node),
            .foregroundColor: color(node.textHex, fallback: .textColor)
                .withAlphaComponent(node.isComplete ? 0.58 : 1),
            .paragraphStyle: paragraph,
        ]
        if node.underline {
            attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue
        }
        if node.strike {
            attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
        }
        let lineCount = max(1, node.title.components(separatedBy: "\n").count)
        let textHeight = max(node.fontSize * 1.3 * CGFloat(lineCount), rect.height - 8)
        let textRect = NSRect(
            x: rect.minX + 9,
            y: rect.midY - textHeight / 2,
            width: max(20, rect.width - 18),
            height: textHeight
        )
        (node.title as NSString).draw(in: textRect, withAttributes: attributes)

        let badges = node.markerLabels + node.contentBadges
        if !badges.isEmpty {
            let badgeAttributes: [NSAttributedString.Key: Any] = [
                .font: NSFont.monospacedSystemFont(ofSize: 7.5, weight: .semibold),
                .foregroundColor: color(node.textHex, fallback: NSColor(calibratedWhite: 0.35, alpha: 1))
                    .withAlphaComponent(0.62),
            ]
            let value = badges.joined(separator: "  ") as NSString
            let size = value.size(withAttributes: badgeAttributes)
            value.draw(
                at: NSPoint(x: rect.maxX - size.width - 8, y: rect.maxY - 14),
                withAttributes: badgeAttributes
            )
        }
    }

    private static func nsFont(_ node: MindmapExportNode) -> NSFont {
        let base: NSFont
        if let family = node.fontFamily?.trimmingCharacters(in: .whitespacesAndNewlines),
           !family.isEmpty,
           let configured = NSFont(name: family, size: node.fontSize) {
            base = configured
        } else {
            base = NSFont.systemFont(ofSize: node.fontSize, weight: nsWeight(node.fontWeight, isRoot: node.isRoot))
        }
        var font = base
        if node.italic {
            font = NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask)
        }
        if node.fontWeight?.lowercased() == "bold" || node.fontWeight?.lowercased() == "700" {
            font = NSFontManager.shared.convert(font, toHaveTrait: .boldFontMask)
        }
        return font
    }

    private static func nsWeight(_ value: String?, isRoot: Bool) -> NSFont.Weight {
        switch value?.lowercased() {
        case "bold", "700", "800", "900": return .bold
        case "600", "semibold": return .semibold
        case "500", "medium": return .medium
        case "300", "light": return .light
        default: return isRoot ? .semibold : .medium
        }
    }

    private static func nsAlignment(_ value: String?) -> NSTextAlignment {
        switch value {
        case "center": return .center
        case "right": return .right
        default: return .left
        }
    }

    private static func svgTextAnchor(_ value: String?) -> String {
        switch value {
        case "center": return "middle"
        case "right": return "end"
        default: return "start"
        }
    }

    private static func svgTextX(rect: CGRect, alignment: String?) -> CGFloat {
        switch alignment {
        case "center": return rect.midX
        case "right": return rect.maxX - 9
        default: return rect.minX + 9
        }
    }

    private static func svgTextDecoration(_ node: MindmapExportNode) -> String {
        var values: [String] = []
        if node.underline { values.append("underline") }
        if node.strike { values.append("line-through") }
        return values.isEmpty ? "" : " text-decoration=\"\(values.joined(separator: " "))\""
    }

    private static func svgFontWeight(_ value: String?, isRoot: Bool) -> String {
        switch value?.lowercased() {
        case "bold", "700", "800", "900": return "700"
        case "600", "semibold": return "600"
        case "500", "medium": return "500"
        case "300", "light": return "300"
        default: return isRoot ? "600" : "500"
        }
    }

    private static func appendPath(
        _ path: NSBezierPath,
        start: CGPoint,
        end: CGPoint,
        vertical: Bool,
        connector: MindmapExportConnector,
        radius: CGFloat
    ) {
        switch connector {
        case .straight:
            path.line(to: end)
        case .elbow:
            if vertical {
                let midY = (start.y + end.y) / 2
                path.line(to: CGPoint(x: start.x, y: midY))
                path.line(to: CGPoint(x: end.x, y: midY))
            } else {
                let midX = (start.x + end.x) / 2
                path.line(to: CGPoint(x: midX, y: start.y))
                path.line(to: CGPoint(x: midX, y: end.y))
            }
            path.line(to: end)
        case .roundedElbow:
            appendRoundedElbow(path, start: start, end: end, vertical: vertical, radius: radius)
        case .curved:
            if vertical {
                let midY = (start.y + end.y) / 2
                path.curve(to: end, controlPoint1: CGPoint(x: start.x, y: midY), controlPoint2: CGPoint(x: end.x, y: midY))
            } else {
                let midX = (start.x + end.x) / 2
                path.curve(to: end, controlPoint1: CGPoint(x: midX, y: start.y), controlPoint2: CGPoint(x: midX, y: end.y))
            }
        }
    }

    private static func appendRoundedElbow(
        _ path: NSBezierPath,
        start: CGPoint,
        end: CGPoint,
        vertical: Bool,
        radius requested: CGFloat
    ) {
        let radius = max(0, requested)
        if vertical {
            let midY = (start.y + end.y) / 2
            let dx = end.x - start.x
            let dy = end.y - start.y
            let r = min(radius, abs(dx) / 2, abs(dy) / 2)
            let xSign: CGFloat = dx >= 0 ? 1 : -1
            let ySign: CGFloat = dy >= 0 ? 1 : -1
            path.line(to: CGPoint(x: start.x, y: midY - ySign * r))
            path.curve(to: CGPoint(x: start.x + xSign * r, y: midY), controlPoint1: CGPoint(x: start.x, y: midY), controlPoint2: CGPoint(x: start.x, y: midY))
            path.line(to: CGPoint(x: end.x - xSign * r, y: midY))
            path.curve(to: CGPoint(x: end.x, y: midY + ySign * r), controlPoint1: CGPoint(x: end.x, y: midY), controlPoint2: CGPoint(x: end.x, y: midY))
        } else {
            let midX = (start.x + end.x) / 2
            let dx = end.x - start.x
            let dy = end.y - start.y
            let r = min(radius, abs(dx) / 2, abs(dy) / 2)
            let xSign: CGFloat = dx >= 0 ? 1 : -1
            let ySign: CGFloat = dy >= 0 ? 1 : -1
            path.line(to: CGPoint(x: midX - xSign * r, y: start.y))
            path.curve(to: CGPoint(x: midX, y: start.y + ySign * r), controlPoint1: CGPoint(x: midX, y: start.y), controlPoint2: CGPoint(x: midX, y: start.y))
            path.line(to: CGPoint(x: midX, y: end.y - ySign * r))
            path.curve(to: CGPoint(x: end.x, y: end.y), controlPoint1: CGPoint(x: midX, y: end.y), controlPoint2: CGPoint(x: midX, y: end.y))
        }
        path.line(to: end)
    }

    private static func svgConnectorPath(
        parent: MindmapExportNode,
        child: MindmapExportNode,
        snapshot: MindmapExportSnapshot
    ) -> String {
        let vertical = parent.rect.midX == child.rect.midX && child.rect.minY >= parent.rect.maxY - 1
        let start: CGPoint
        let end: CGPoint
        if vertical {
            start = CGPoint(x: parent.rect.midX, y: parent.rect.maxY)
            end = CGPoint(x: child.rect.midX, y: child.rect.minY)
        } else if child.rect.midX >= parent.rect.midX {
            start = CGPoint(x: parent.rect.maxX, y: parent.rect.midY)
            end = CGPoint(x: child.rect.minX, y: child.rect.midY)
        } else {
            start = CGPoint(x: parent.rect.minX, y: parent.rect.midY)
            end = CGPoint(x: child.rect.maxX, y: child.rect.midY)
        }
        switch snapshot.connector {
        case .straight:
            return "M \(number(start.x)) \(number(start.y)) L \(number(end.x)) \(number(end.y))"
        case .elbow:
            if vertical {
                let midY = (start.y + end.y) / 2
                return "M \(number(start.x)) \(number(start.y)) L \(number(start.x)) \(number(midY)) L \(number(end.x)) \(number(midY)) L \(number(end.x)) \(number(end.y))"
            }
            let midX = (start.x + end.x) / 2
            return "M \(number(start.x)) \(number(start.y)) L \(number(midX)) \(number(start.y)) L \(number(midX)) \(number(end.y)) L \(number(end.x)) \(number(end.y))"
        case .curved:
            if vertical {
                let midY = (start.y + end.y) / 2
                return "M \(number(start.x)) \(number(start.y)) C \(number(start.x)) \(number(midY)), \(number(end.x)) \(number(midY)), \(number(end.x)) \(number(end.y))"
            }
            let midX = (start.x + end.x) / 2
            return "M \(number(start.x)) \(number(start.y)) C \(number(midX)) \(number(start.y)), \(number(midX)) \(number(end.y)), \(number(end.x)) \(number(end.y))"
        case .roundedElbow:
            return elbowPathWithQuads(start: start, end: end, vertical: vertical, radius: snapshot.connectorRadius)
        }
    }

    private static func elbowPathWithQuads(start: CGPoint, end: CGPoint, vertical: Bool, radius requested: CGFloat) -> String {
        let r = max(0, requested)
        if vertical {
            let midY = (start.y + end.y) / 2
            let dx = end.x - start.x
            let dy = end.y - start.y
            let rr = min(r, abs(dx) / 2, abs(dy) / 2)
            let xSign: CGFloat = dx >= 0 ? 1 : -1
            let ySign: CGFloat = dy >= 0 ? 1 : -1
            return "M \(number(start.x)) \(number(start.y)) L \(number(start.x)) \(number(midY - ySign * rr)) Q \(number(start.x)) \(number(midY)) \(number(start.x + xSign * rr)) \(number(midY)) L \(number(end.x - xSign * rr)) \(number(midY)) Q \(number(end.x)) \(number(midY)) \(number(end.x)) \(number(midY + ySign * rr)) L \(number(end.x)) \(number(end.y))"
        }
        let midX = (start.x + end.x) / 2
        let dx = end.x - start.x
        let dy = end.y - start.y
        let rr = min(r, abs(dx) / 2, abs(dy) / 2)
        let xSign: CGFloat = dx >= 0 ? 1 : -1
        let ySign: CGFloat = dy >= 0 ? 1 : -1
        return "M \(number(start.x)) \(number(start.y)) L \(number(midX - xSign * rr)) \(number(start.y)) Q \(number(midX)) \(number(start.y)) \(number(midX)) \(number(start.y + ySign * rr)) L \(number(midX)) \(number(end.y - ySign * rr)) Q \(number(midX)) \(number(end.y)) \(number(end.x)) \(number(end.y))"
    }

    private static func report(
        _ callback: ((Double) -> Void)?,
        completed: Int,
        total: Int,
        range: ClosedRange<Double>
    ) {
        guard let callback, total > 0 else { return }
        if completed == total || completed.isMultiple(of: max(1, total / 100)) {
            let fraction = Double(completed) / Double(total)
            callback(range.lowerBound + (range.upperBound - range.lowerBound) * fraction)
        }
    }

    private static func flip(_ point: CGPoint, snapshot: MindmapExportSnapshot, canvasHeight: CGFloat) -> CGPoint {
        CGPoint(x: point.x - snapshot.bounds.minX + 56, y: canvasHeight - (point.y - snapshot.bounds.minY + 56))
    }

    private static func flip(_ rect: CGRect, snapshot: MindmapExportSnapshot, canvasHeight: CGFloat) -> NSRect {
        NSRect(
            x: rect.minX - snapshot.bounds.minX + 56,
            y: canvasHeight - (rect.maxY - snapshot.bounds.minY + 56),
            width: rect.width,
            height: rect.height
        )
    }

    private static func color(_ hex: String, fallback: NSColor) -> NSColor {
        NSColor(hex: hex) ?? fallback
    }

    private static func number(_ value: CGFloat) -> String {
        String(format: "%.2f", Double(value))
    }

    private static func escape(_ value: String) -> String {
        value
            .replacingOccurrences(of: "&", with: "&amp;")
            .replacingOccurrences(of: "<", with: "&lt;")
            .replacingOccurrences(of: ">", with: "&gt;")
            .replacingOccurrences(of: "\"", with: "&quot;")
            .replacingOccurrences(of: "'", with: "&apos;")
    }
}

private extension NSColor {
    convenience init?(hex: String) {
        let value = hex.trimmingCharacters(in: CharacterSet(charactersIn: "#")).uppercased()
        guard value.count == 6 || value.count == 8,
              let raw = UInt64(value, radix: 16) else {
            return nil
        }
        if value.count == 8 {
            self.init(
                calibratedRed: CGFloat((raw >> 24) & 0xFF) / 255,
                green: CGFloat((raw >> 16) & 0xFF) / 255,
                blue: CGFloat((raw >> 8) & 0xFF) / 255,
                alpha: CGFloat(raw & 0xFF) / 255
            )
        } else {
            self.init(
                calibratedRed: CGFloat((raw >> 16) & 0xFF) / 255,
                green: CGFloat((raw >> 8) & 0xFF) / 255,
                blue: CGFloat(raw & 0xFF) / 255,
                alpha: 1
            )
        }
    }
}
