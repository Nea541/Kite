import Foundation

// Explicit wire mapping keeps the Swift presentation DTOs separate from the
// canonical capability protocol (including payloads of associated-value enums).
private struct MindmapWire {
    let value: [String: Any]

    static func invalid(_ field: String) -> KiteCapabilityClientError {
        .invalidResponse("Mindmap 能力响应字段无效：\(field)")
    }

    func required<T>(_ key: String) throws -> T {
        guard let result: T = optional(key) else { throw Self.invalid(key) }
        return result
    }

    func optional<T>(_ key: String) -> T? { value[key] as? T }

    func object(_ key: String) throws -> Self {
        Self(value: try required(key))
    }

    func array(_ key: String) throws -> [Self] {
        let items: [[String: Any]] = try required(key)
        return items.map(Self.init(value:))
    }
}

extension MindmapSheetEditDto {
    fileprivate var mindmapWire: Any {
        switch self {
        case let .rename(topicId, title): return ["rename": ["topic_id": topicId, "title": title]]
        case let .addChild(parentId, topicId, title): return ["add_child": ["parent_id": parentId, "topic_id": topicId, "title": title]]
        case let .addSibling(topicId, title): return ["add_sibling": ["topic_id": topicId, "title": title]]
        case let .insertSiblingBefore(topicId, title): return ["insert_sibling_before": ["topic_id": topicId, "title": title]]
        case let .newParent(topicId, title): return ["new_parent": ["topic_id": topicId, "title": title]]
        case let .moveUp(topicId): return ["move_up": ["topic_id": topicId]]
        case let .moveDown(topicId): return ["move_down": ["topic_id": topicId]]
        case let .paste(parentId, topicJson): return ["paste": ["parent_id": parentId, "topic_json": topicJson]]
        case let .delete(topicId): return ["delete": ["topic_id": topicId]]
        case let .reparent(topicId, newParentId, index): return ["reparent": ["topic_id": topicId, "new_parent_id": newParentId, "index": index]]
        case let .note(topicId, edit): return ["note": ["topic_id": topicId, "edit": edit.mindmapWire]]
        case let .hyperlink(topicId, href): return ["hyperlink": ["topic_id": topicId, "href": href as Any]]
        case let .image(topicId, edit): return ["image": ["topic_id": topicId, "edit": edit.mindmapWire]]
        case let .attachment(edit): return ["attachment": ["edit": edit.mindmapWire]]
        case let .relationship(edit): return ["relationship": ["edit": edit.mindmapWire]]
        case let .boundary(edit): return ["boundary": ["edit": edit.mindmapWire]]
        case let .summary(edit): return ["summary": ["edit": edit.mindmapWire]]
        }
    }
}

extension MindmapFieldValueDto {
    fileprivate var mindmapWire: Any {
        switch self {
        case let .set(valueJson): return ["set": ["value_json": valueJson]]
        case .delete: return "delete"
        }
    }
}

extension MindmapObjectFieldPatchDto {
    fileprivate var mindmapWire: [String: Any] {
        [
            "path": path,
            "value": value.mindmapWire,
        ]
    }
}

extension MindmapNoteEditDto {
    fileprivate var mindmapWire: Any {
        switch self {
        case let .set(fields): return ["set": ["fields": fields.map(\.mindmapWire)]]
        case .delete: return "delete"
        }
    }
}

extension MindmapImageEditDto {
    fileprivate var mindmapWire: Any {
        switch self {
        case let .set(fields): return ["set": ["fields": fields.map(\.mindmapWire)]]
        case .delete: return "delete"
        }
    }
}

extension MindmapAttachmentEditDto {
    fileprivate var mindmapWire: Any {
        switch self {
        case let .add(parentTopicId, topicId, title, href, fields): return ["add": ["parent_topic_id": parentTopicId, "topic_id": topicId, "title": title, "href": href, "fields": fields.map(\.mindmapWire)]]
        case let .update(topicId, title, href, fields): return ["update": ["topic_id": topicId, "title": title as Any, "href": href as Any, "fields": fields.map(\.mindmapWire)]]
        case let .delete(topicId): return ["delete": ["topic_id": topicId]]
        }
    }
}

extension MindmapRelationshipEditDto {
    fileprivate var mindmapWire: Any {
        switch self {
        case let .add(relationshipId, end1TopicId, end2TopicId, fields): return ["add": ["relationship_id": relationshipId, "end1_topic_id": end1TopicId, "end2_topic_id": end2TopicId, "fields": fields.map(\.mindmapWire)]]
        case let .update(relationshipId, fields): return ["update": ["relationship_id": relationshipId, "fields": fields.map(\.mindmapWire)]]
        case let .delete(relationshipId): return ["delete": ["relationship_id": relationshipId]]
        }
    }
}

extension MindmapBoundaryEditDto {
    fileprivate var mindmapWire: Any {
        switch self {
        case let .add(ownerTopicId, boundaryId, range, fields): return ["add": ["owner_topic_id": ownerTopicId, "boundary_id": boundaryId, "range": range, "fields": fields.map(\.mindmapWire)]]
        case let .update(boundaryId, fields): return ["update": ["boundary_id": boundaryId, "fields": fields.map(\.mindmapWire)]]
        case let .delete(boundaryId): return ["delete": ["boundary_id": boundaryId]]
        }
    }
}

extension MindmapSummaryEditDto {
    fileprivate var mindmapWire: Any {
        switch self {
        case let .add(ownerTopicId, summaryId, topicId, range, title, summaryFields, topicFields): return ["add": ["owner_topic_id": ownerTopicId, "summary_id": summaryId, "topic_id": topicId, "range": range, "title": title, "summary_fields": summaryFields.map(\.mindmapWire), "topic_fields": topicFields.map(\.mindmapWire)]]
        case let .update(summaryId, summaryFields, topicTitle, topicFields): return ["update": ["summary_id": summaryId, "summary_fields": summaryFields.map(\.mindmapWire), "topic_title": topicTitle as Any, "topic_fields": topicFields.map(\.mindmapWire)]]
        case let .delete(summaryId): return ["delete": ["summary_id": summaryId]]
        }
    }
}

extension MindmapDocumentStylePatchDto {
    fileprivate var mindmapWire: [String: Any] {
        [
            "structure": structure.mindmapWire,
            "connector_kind": connectorKind.mindmapWire,
            "connector_corner_radius": connectorCornerRadius as Any,
            "connector_width": connectorWidth as Any,
            "connector_color": connectorColor as Any,
            "connector_pattern": connectorPattern as Any,
        ]
    }
}

extension MindmapTopicStyleDto {
    fileprivate var mindmapWire: [String: Any] {
        [
            "font_family": fontFamily as Any,
            "font_size": fontSize as Any,
            "font_weight": fontWeight as Any,
            "italic": italic as Any,
            "underline": underline as Any,
            "strike": strike as Any,
            "text_color": textColor as Any,
            "alignment": alignment as Any,
            "line_height": lineHeight as Any,
            "letter_spacing": letterSpacing as Any,
            "node_fill": nodeFill as Any,
            "border_color": borderColor as Any,
            "border_width": borderWidth as Any,
            "border_pattern": borderPattern as Any,
            "corner_radius": cornerRadius as Any,
        ]
    }
}

extension MindmapDateRequestDto {
    fileprivate var mindmapWire: [String: Any] {
        [
            "date": date,
            "time": time as Any,
            "style": style.mindmapWire,
            "precision": precision.mindmapWire,
            "target": target.mindmapWire,
            "placement": placement.mindmapWire,
            "kind": kind.mindmapWire,
            "system_date_order": systemDateOrder?.mindmapWire as Any,
            "system_date_separator": systemDateSeparator as Any,
        ]
    }
}

extension MindmapConversionOptionsDto {
    fileprivate var mindmapWire: [String: Any] {
        [
            "preset": preset.mindmapWire,
            "split_content": splitContent,
            "preserve_original_paragraphs": preserveOriginalParagraphs,
            "merge_short_fragments": mergeShortFragments,
            "min_fragment_chars": minFragmentChars,
            "max_title_chars": maxTitleChars,
            "max_nodes": maxNodes,
            "max_depth": maxDepth,
            "include_source_path": includeSourcePath,
            "table_strategy": tableStrategy.mindmapWire,
            "code_strategy": codeStrategy.mindmapWire,
            "image_strategy": imageStrategy.mindmapWire,
        ]
    }
}

extension MindmapDocumentStyleDto {
    fileprivate init(mindmapWire wire: MindmapWire) throws {
        self.init(
            structure: try MindmapGraphStructureDto(mindmapWire: wire.required("structure")),
            connectorKind: try MindmapConnectorKindDto(mindmapWire: wire.required("connector_kind")),
            connectorCornerRadius: wire.optional("connector_corner_radius"),
            connectorWidth: wire.optional("connector_width"),
            connectorColor: wire.optional("connector_color"),
            connectorPattern: wire.optional("connector_pattern")
        )
    }
}

extension MindmapImportFormatDto {
    fileprivate init(mindmapWire wire: MindmapWire) throws {
        self.init(
            id: try wire.required("id"),
            displayName: try wire.required("display_name"),
            extensions: try wire.required("extensions"),
            supported: try wire.required("supported"),
            supportNote: try wire.required("support_note")
        )
    }
}

extension MindmapImportSourceDto {
    fileprivate init(mindmapWire wire: MindmapWire) throws {
        self.init(
            path: try wire.required("path"),
            fileName: try wire.required("file_name"),
            format: try MindmapImportFormatDto(mindmapWire: wire.object("format")),
            defaultOutputPath: try wire.required("default_output_path")
        )
    }
}

extension MindmapConversionPreviewDto {
    fileprivate init(mindmapWire wire: MindmapWire) throws {
        self.init(
            source: try MindmapImportSourceDto(mindmapWire: wire.object("source")),
            outputPath: try wire.required("output_path"),
            documentTitle: try wire.required("document_title"),
            sourceSha256: try wire.required("source_sha256"),
            preset: try MindmapImportPresetDto(mindmapWire: wire.required("preset")),
            nodeCount: try wire.required("node_count"),
            structureNodeCount: try wire.required("structure_node_count"),
            contentNodeCount: try wire.required("content_node_count"),
            maxDepth: try wire.required("max_depth"),
            noteCount: try wire.required("note_count"),
            linkCount: try wire.required("link_count"),
            attachmentCount: try wire.required("attachment_count"),
            tableCount: try wire.required("table_count"),
            splitFragments: try wire.required("split_fragments"),
            mergedFragments: try wire.required("merged_fragments"),
            truncatedTitles: try wire.required("truncated_titles"),
            skippedItems: try wire.required("skipped_items"),
            structureConfidence: try wire.required("structure_confidence"),
            inferredHeadingCount: try wire.required("inferred_heading_count"),
            ambiguousShortLineCount: try wire.required("ambiguous_short_line_count"),
            warnings: try wire.array("warnings").map(MindmapImportWarningDto.init(mindmapWire:)),
            sampleTreeJson: try wire.required("sample_tree_json"),
            sampledNodeCount: try wire.required("sampled_node_count")
        )
    }
}

extension MindmapConversionResultDto {
    fileprivate init(mindmapWire wire: MindmapWire) throws {
        self.init(
            outputPath: try wire.required("output_path"),
            sourceSha256: try wire.required("source_sha256"),
            outputSha256: try wire.required("output_sha256"),
            sourceUnchanged: try wire.required("source_unchanged"),
            nodeCount: try wire.required("node_count"),
            maxDepth: try wire.required("max_depth"),
            warnings: try wire.array("warnings").map(MindmapImportWarningDto.init(mindmapWire:))
        )
    }
}

extension MindmapImportWarningDto {
    fileprivate init(mindmapWire wire: MindmapWire) throws {
        self.init(
            code: try wire.required("code"),
            severity: try wire.required("severity"),
            message: try wire.required("message"),
            location: wire.optional("location")
        )
    }
}

extension MindmapConnectorKindDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .curved: return "curved"
        case .straight: return "straight"
        case .elbow: return "elbow"
        case .roundedElbow: return "rounded_elbow"
        case .unknown: return "unknown"
        }
    }
    fileprivate init(mindmapWire value: String) throws {
        switch value {
        case "curved": self = .curved
        case "straight": self = .straight
        case "elbow": self = .elbow
        case "rounded_elbow": self = .roundedElbow
        case "unknown": self = .unknown
        default: throw MindmapWire.invalid(value)
        }
    }
}

extension MindmapDateKindDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .date: return "date"
        case .due: return "due"
        }
    }
}

extension MindmapDatePartOrderDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .yearMonthDay: return "year_month_day"
        case .monthDayYear: return "month_day_year"
        case .dayMonthYear: return "day_month_year"
        }
    }
}

extension MindmapDatePlacementDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .start: return "start"
        case .end: return "end"
        }
    }
}

extension MindmapDatePrecisionDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .dateOnly: return "date_only"
        case .minutes: return "minutes"
        case .seconds: return "seconds"
        }
    }
}

extension MindmapDateStyleDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .iso: return "iso"
        case .chinese: return "chinese"
        case .englishUs: return "english_us"
        case .system: return "system"
        }
    }
}

extension MindmapDateTargetDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .title: return "title"
        case .note: return "note"
        }
    }
}

extension MindmapGraphStructureDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .mindMap: return "mind_map"
        case .logicRight: return "logic_right"
        case .logicLeft: return "logic_left"
        case .orgChart: return "org_chart"
        case .tree: return "tree"
        case .unknown: return "unknown"
        }
    }
    fileprivate init(mindmapWire value: String) throws {
        switch value {
        case "mind_map": self = .mindMap
        case "logic_right": self = .logicRight
        case "logic_left": self = .logicLeft
        case "org_chart": self = .orgChart
        case "tree": self = .tree
        case "unknown": self = .unknown
        default: throw MindmapWire.invalid(value)
        }
    }
}

extension MindmapImportCodeStrategyDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .topicNote: return "topic_note"
        case .parentNote: return "parent_note"
        }
    }
}

extension MindmapImportImageStrategyDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .topicLink: return "topic_link"
        case .parentNote: return "parent_note"
        }
    }
}

extension MindmapImportPresetDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .structureFirst: return "structure_first"
        case .expandedContent: return "expanded_content"
        case .strictOutline: return "strict_outline"
        case .sentenceSplit: return "sentence_split"
        }
    }
    fileprivate init(mindmapWire value: String) throws {
        switch value {
        case "structure_first": self = .structureFirst
        case "expanded_content": self = .expandedContent
        case "strict_outline": self = .strictOutline
        case "sentence_split": self = .sentenceSplit
        default: throw MindmapWire.invalid(value)
        }
    }
}

extension MindmapImportTableStrategyDto {
    fileprivate var mindmapWire: String {
        switch self {
        case .note: return "note"
        case .rowsAsTopics: return "rows_as_topics"
        }
    }
}

extension KiteCapabilityClient {
    func mindmapFormats() throws -> [MindmapImportFormatDto] {
        let response = try invoke("mindmap_import_inspect", arguments: ["operation": "formats"])
        return try MindmapWire(value: response.object).array("formats").map(MindmapImportFormatDto.init(mindmapWire:))
    }

    func mindmapImportSource(path: String) throws -> MindmapImportSourceDto? {
        let response = try invoke("mindmap_import_inspect", arguments: ["operation": "detect", "source_path": path])
        guard !(response.object["source"] is NSNull) else { return nil }
        return try MindmapImportSourceDto(mindmapWire: MindmapWire(value: response.object).object("source"))
    }

    func mindmapImportPreview(sourcePath: String, options: MindmapConversionOptionsDto) throws -> MindmapConversionPreviewDto {
        do {
            let response = try invoke("mindmap_import_inspect", arguments: [
                "operation": "preview", "source_path": sourcePath, "options": options.mindmapWire,
            ], timeoutMs: 60_000)
            return try MindmapConversionPreviewDto(mindmapWire: MindmapWire(value: response.object))
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func mindmapImportConvert(
        sourcePath: String,
        expectedSourceSha256: String,
        outputPath: String,
        overwriteExistingOutput: Bool,
        options: MindmapConversionOptionsDto,
        idempotencyKey: String
    ) throws -> MindmapConversionResultDto {
        do {
            let response = try invoke("mindmap_import_convert", arguments: [
                "source_path": sourcePath, "expected_source_sha256": expectedSourceSha256,
                "output_path": outputPath, "overwrite": overwriteExistingOutput, "options": options.mindmapWire,
            ], mutating: true, confirmed: true, idempotencyKey: idempotencyKey, timeoutMs: 60_000)
            return try MindmapConversionResultDto(mindmapWire: MindmapWire(value: response.object))
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    private func mindmapContent(_ content: String, sheet: Int, request: [String: Any]) throws -> MindmapWire {
        let result = try invoke("mindmap_content", arguments: [
            "content_json": content, "sheet_index": sheet, "request": request,
        ])
        return MindmapWire(value: result.object)
    }

    func mindmapStyle(_ content: String, sheet: Int) throws -> MindmapDocumentStyleDto {
        try MindmapDocumentStyleDto(mindmapWire: mindmapContent(content, sheet: sheet, request: ["operation": "style"]))
    }

    func mindmapScene(
        _ content: String, sheet: Int, collapsed: [String], structure: MindmapGraphStructureDto,
        connector: MindmapConnectorKindDto
    ) throws -> String {
        try mindmapContent(content, sheet: sheet, request: [
            "operation": "scene", "collapsed_topic_ids": collapsed,
            "structure": structure.mindmapWire, "connector_kind": connector.mindmapWire, "zoom": 1.0,
        ]).required("scene_json")
    }

    func mindmapEditedContent(_ content: String, sheet: Int, edit: KiteMindmapContentEdit) throws -> String {
        try mindmapContent(content, sheet: sheet, request: edit.wire).required("content_json")
    }
}

enum KiteMindmapContentEdit {
    case sheet(MindmapSheetEditDto)
    case graphStyle(MindmapDocumentStylePatchDto)
    case topicStyle(topic: String, style: MindmapTopicStyleDto)
    case priority(topic: String, level: UInt8)
    case taskProgress(topic: String, marker: String)
    case addMarker(topic: String, marker: String)
    case removeMarker(topic: String, marker: String)
    case todo(topic: String)
    case date(topic: String, request: MindmapDateRequestDto)

    fileprivate var wire: [String: Any] {
        switch self {
        case .sheet(let edit): return ["operation": "sheet_edit", "edit": edit.mindmapWire]
        case .graphStyle(let patch): return ["operation": "graph_style", "patch": patch.mindmapWire]
        case .topicStyle(let topic, let style): return ["operation": "topic_style", "topic_id": topic, "style": style.mindmapWire]
        case .priority(let topic, let level): return ["operation": "priority", "topic_id": topic, "level": level]
        case .taskProgress(let topic, let marker): return ["operation": "task_progress", "topic_id": topic, "marker_id": marker]
        case .addMarker(let topic, let marker): return ["operation": "add_marker", "topic_id": topic, "marker_id": marker]
        case .removeMarker(let topic, let marker): return ["operation": "remove_marker", "topic_id": topic, "marker_id": marker]
        case .todo(let topic): return ["operation": "toggle_todo", "topic_id": topic]
        case .date(let topic, let request): return ["operation": "insert_date", "topic_id": topic, "request": request.mindmapWire]
        }
    }
}
