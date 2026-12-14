import Foundation

@main
struct KiteCodeIntelligenceSmoke {
    static func main() throws {
        let source = """
        import Foundation

        struct ExampleType {
            let value: Int
            func render(_ item: ExampleType) -> String {
                // ExampleType in comments is not a definition
                let text = "ExampleType"
                return text
            }
        }
        """

        let tokens = KiteCodeSyntaxHighlighter.tokens(in: source, language: "swift")
        precondition(tokens.contains { token in
            token.kind == .keyword
                && (source as NSString).substring(with: token.range) == "struct"
        })
        precondition(tokens.contains { token in
            token.kind == .type
                && (source as NSString).substring(with: token.range) == "ExampleType"
        })
        precondition(tokens.contains { token in
            token.kind == .comment
                && (source as NSString).substring(with: token.range).contains("ExampleType")
        })
        precondition(tokens.contains { token in
            token.kind == .string
                && (source as NSString).substring(with: token.range) == "\"ExampleType\""
        })

        let symbolOffset = (source as NSString).range(of: "ExampleType", options: [], range: NSRange(location: 90, length: 80)).location
        let symbol = KiteCodeSymbolLocator.symbol(in: source, atUTF16Offset: symbolOffset)
        precondition(symbol?.name == "ExampleType")

        let html = "<section class=\"hero\" data-state=\"ready\"></section>"
        let htmlTokens = KiteCodeSyntaxHighlighter.tokens(in: html, language: "html")
        precondition(htmlTokens.contains {
            $0.kind == .tag && (html as NSString).substring(with: $0.range) == "section"
        })
        precondition(htmlTokens.contains {
            $0.kind == .attribute && (html as NSString).substring(with: $0.range) == "data-state"
        })

        let diff = "--- a/File.swift\n+++ b/File.swift\n@@ -1 +1 @@\n-old\n+new\n"
        let diffTokens = KiteCodeSyntaxHighlighter.tokens(in: diff, language: "diff")
        precondition(diffTokens.contains { $0.kind == .deleted })
        precondition(diffTokens.contains { $0.kind == .inserted })

        let callOnlySource = """
        func execute() {
            return Callback()
        }
        """
        let callOnly = KiteCodeNavigationResolver.definitions(
            of: "Callback",
            in: callOnlySource,
            path: "/tmp/CallOnly.swift",
            language: "swift"
        )
        precondition(callOnly.isEmpty)

        let rankedSource = """
        let ExampleType = "struct ExampleType {}"
        struct ExampleType {}
        func use(_ value: ExampleType) {}
        """
        let ranked = KiteCodeNavigationResolver.definitions(
            of: "ExampleType",
            in: rankedSource,
            path: "/tmp/Ranked.swift",
            language: "swift"
        )
        precondition(ranked.first?.line == 2)

        let stringOnlySource = """
        let text = "struct Phantom {}"
        struct Phantom {}
        """
        let literalOffset = (stringOnlySource as NSString).range(of: "Phantom").location
        precondition(KiteCodeSymbolLocator.navigableSymbol(
            in: stringOnlySource,
            atUTF16Offset: literalOffset,
            language: "swift"
        ) == nil)

        let stringOnly = KiteCodeNavigationResolver.definitions(
            of: "Phantom",
            in: stringOnlySource,
            path: "/tmp/Phantom.swift",
            language: "swift"
        )
        precondition(stringOnly.first?.line == 2)
        precondition(!stringOnly.contains { $0.line == 1 })

        let definitions = KiteCodeNavigationResolver.definitions(
            of: "ExampleType",
            in: source,
            path: "/tmp/Example.swift",
            language: "swift"
        )
        precondition(definitions.contains { $0.line == 3 && $0.name == "ExampleType" })

        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-code-intelligence-smoke-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let definitionPath = root.appendingPathComponent("Definition.swift")
        let usagePath = root.appendingPathComponent("Usage.swift")
        try "struct SharedThing {}\n".write(to: definitionPath, atomically: true, encoding: .utf8)
        try "let thing: SharedThing\n".write(to: usagePath, atomically: true, encoding: .utf8)

        let jsPath = root.appendingPathComponent("Navigation.ts")
        try """
        const navigate = (value: string) => value
        navigate("x")
        """.write(to: jsPath, atomically: true, encoding: .utf8)
        let arrow = KiteCodeNavigationResolver.definitions(
            of: "navigate",
            in: try String(contentsOf: jsPath, encoding: .utf8),
            path: jsPath.path,
            language: "typescript"
        )
        precondition(arrow.first?.line == 1)
        precondition(arrow.first?.length == "navigate".utf16.count)

        let consumerPath = root.appendingPathComponent("Consumer.swift")
        let consumerSource = "var onOpenCodeLocation: ((SharedThing) -> Void)?\n"
        try consumerSource.write(to: consumerPath, atomically: true, encoding: .utf8)
        let consumerOffset = (consumerSource as NSString).range(of: "SharedThing").location
        let consumerSymbol = KiteCodeSymbolLocator.navigableSymbol(
            in: consumerSource,
            atUTF16Offset: consumerOffset,
            language: "swift"
        )
        precondition(consumerSymbol?.name == "SharedThing")
        let consumerDefinitions = KiteCodeNavigationResolver.definitions(
            of: "SharedThing",
            in: consumerSource,
            path: consumerPath.path,
            language: "swift",
            repositoryRoot: root.path,
            cursorLine: 1
        )
        precondition(consumerDefinitions.first.map {
            URL(fileURLWithPath: $0.path).lastPathComponent == "Definition.swift"
        } == true)

        let crossFile = KiteCodeNavigationResolver.definitions(
            of: "SharedThing",
            in: "let thing: SharedThing\n",
            path: usagePath.path,
            language: "swift",
            repositoryRoot: root.path,
            cursorLine: 1
        )
        precondition(crossFile.contains {
            URL(fileURLWithPath: $0.path).lastPathComponent == "Definition.swift" && $0.line == 1
        })

        print("Kite code intelligence smoke passed")
    }
}
