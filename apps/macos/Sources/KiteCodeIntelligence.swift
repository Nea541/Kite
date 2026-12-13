import AppKit
import Foundation

enum KiteCodeTokenKind: String, Sendable {
    case keyword
    case builtin
    case type
    case string
    case number
    case comment
    case function
    case property
    case attribute
    case decorator
    case tag
    case heading
    case emphasis
    case link
    case inserted
    case deleted
}

struct KiteCodeToken: Equatable, Sendable {
    let location: Int
    let length: Int
    let kind: KiteCodeTokenKind

    var range: NSRange { NSRange(location: location, length: length) }
}

struct KiteCodeSymbol: Equatable, Sendable {
    let name: String
    let range: NSRange
    let line: Int
    let column: Int
}

struct KiteCodeLocation: Identifiable, Hashable, Sendable {
    let path: String
    let line: Int
    let column: Int
    let length: Int
    let name: String
    let preview: String

    var id: String { "\(path):\(line):\(column):\(name)" }
}

private enum KiteCodeLanguageFamily: String, Sendable {
    case swift
    case rust
    case javascript
    case typescript
    case python
    case cFamily
    case go
    case shell
    case json
    case yaml
    case toml
    case html
    case css
    case sql
    case markdown
    case ruby
    case php
    case lua
    case diff
    case plain

    init(language: String) {
        switch language.lowercased() {
        case "swift": self = .swift
        case "rust": self = .rust
        case "javascript", "jsx": self = .javascript
        case "typescript", "tsx": self = .typescript
        case "python": self = .python
        case "c", "cpp", "csharp", "java", "kotlin", "objective-c", "objective-cpp", "proto":
            self = .cFamily
        case "go": self = .go
        case "bash", "shell", "sh", "zsh", "fish", "make", "cmake": self = .shell
        case "json", "jsonc": self = .json
        case "yaml", "yml": self = .yaml
        case "toml", "ini": self = .toml
        case "html", "xml", "svg": self = .html
        case "css", "scss", "sass", "less": self = .css
        case "sql": self = .sql
        case "markdown", "mdx": self = .markdown
        case "ruby": self = .ruby
        case "php": self = .php
        case "lua": self = .lua
        case "diff", "patch": self = .diff
        default: self = .plain
        }
    }

    var keywords: Set<String> {
        switch self {
        case .swift:
            return [
                "actor", "any", "as", "associatedtype", "async", "await", "break", "case",
                "catch", "class", "continue", "default", "defer", "deinit", "do", "else",
                "enum", "extension", "fallthrough", "false", "fileprivate", "for", "func",
                "guard", "if", "import", "in", "indirect", "init", "inout", "internal", "is",
                "let", "nil", "nonisolated", "open", "operator", "private", "protocol",
                "public", "repeat", "rethrows", "return", "self", "Self", "some", "static",
                "struct", "subscript", "super", "switch", "throw", "throws", "true", "try",
                "typealias", "var", "where", "while",
            ]
        case .rust:
            return [
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
                "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop",
                "macro", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
                "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
                "while", "yield",
            ]
        case .javascript, .typescript:
            return [
                "abstract", "as", "async", "await", "break", "case", "catch", "class", "const",
                "continue", "debugger", "declare", "default", "delete", "do", "else", "enum",
                "export", "extends", "false", "finally", "for", "from", "function", "if",
                "implements", "import", "in", "instanceof", "interface", "keyof", "let",
                "namespace", "new", "null", "of", "private", "protected", "public", "readonly",
                "return", "static", "super", "switch", "this", "throw", "true", "try", "type",
                "typeof", "undefined", "var", "void", "while", "with", "yield",
            ]
        case .python:
            return [
                "False", "None", "True", "and", "as", "assert", "async", "await", "break",
                "class", "continue", "def", "del", "elif", "else", "except", "finally", "for",
                "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or",
                "pass", "raise", "return", "try", "while", "with", "yield",
            ]
        case .cFamily:
            return [
                "abstract", "auto", "break", "case", "catch", "char", "class", "const",
                "continue", "default", "delete", "do", "double", "else", "enum", "explicit",
                "extends", "extern", "false", "final", "finally", "float", "for", "friend",
                "goto", "if", "implements", "import", "inline", "int", "interface", "internal",
                "long", "namespace", "new", "nullptr", "override", "package", "private",
                "protected", "public", "register", "return", "short", "signed", "sizeof",
                "static", "struct", "super", "switch", "synchronized", "template", "this",
                "throw", "throws", "true", "try", "typedef", "typename", "union", "unsigned",
                "using", "virtual", "void", "volatile", "while",
            ]
        case .go:
            return [
                "break", "case", "chan", "const", "continue", "default", "defer", "else",
                "fallthrough", "false", "for", "func", "go", "goto", "if", "import", "interface",
                "map", "nil", "package", "range", "return", "select", "struct", "switch", "true",
                "type", "var",
            ]
        case .shell:
            return [
                "case", "declare", "do", "done", "elif", "else", "esac", "export", "fi", "for",
                "function", "if", "in", "local", "readonly", "return", "select", "then", "time",
                "until", "while",
            ]
        case .json, .yaml, .toml:
            return ["false", "null", "true"]
        case .html:
            return ["DOCTYPE", "doctype"]
        case .css:
            return ["important", "inherit", "initial", "none", "revert", "unset"]
        case .sql:
            return [
                "all", "alter", "and", "as", "asc", "begin", "by", "case", "create", "database",
                "default", "delete", "desc", "distinct", "drop", "else", "end", "exists", "false",
                "foreign", "from", "full", "function", "group", "having", "in", "index", "inner",
                "insert", "into", "is", "join", "key", "left", "limit", "not", "null", "offset",
                "on", "or", "order", "outer", "primary", "procedure", "references", "right",
                "schema", "select", "set", "table", "then", "trigger", "true", "union", "unique",
                "update", "values", "view", "when", "where", "with",
            ]
        case .markdown:
            return []
        case .ruby:
            return [
                "and", "begin", "break", "case", "class", "def", "do", "else", "elsif", "end",
                "ensure", "extend", "false", "for", "if", "in", "include", "module", "next",
                "nil", "not", "or", "redo", "require", "rescue", "retry", "return", "self",
                "super", "then", "true", "undef", "unless", "until", "when", "while", "yield",
            ]
        case .php:
            return [
                "abstract", "and", "array", "as", "break", "case", "catch", "class", "clone",
                "const", "continue", "declare", "default", "do", "echo", "else", "elseif",
                "empty", "extends", "false", "final", "finally", "fn", "for", "foreach",
                "function", "global", "if", "implements", "include", "instanceof", "interface",
                "isset", "namespace", "new", "null", "or", "private", "protected", "public",
                "require", "return", "static", "switch", "throw", "trait", "true", "try", "use",
                "var", "while", "yield",
            ]
        case .lua:
            return [
                "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto",
                "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true",
                "until", "while",
            ]
        case .diff, .plain:
            return []
        }
    }

    var builtins: Set<String> {
        switch self {
        case .swift:
            return [
                "Any", "Array", "Bool", "Character", "Data", "Date", "Dictionary", "Double",
                "Error", "Float", "Int", "Never", "Optional", "Result", "Set", "String", "URL",
                "Void",
            ]
        case .rust:
            return [
                "Arc", "Box", "Err", "HashMap", "HashSet", "None", "Ok", "Option", "Rc", "Result",
                "Some", "String", "Vec", "bool", "char", "f32", "f64", "i8", "i16", "i32", "i64",
                "i128", "isize", "str", "u8", "u16", "u32", "u64", "u128", "usize", "vec",
            ]
        case .javascript, .typescript:
            return [
                "Array", "Boolean", "Date", "Error", "JSON", "Map", "Math", "Number", "Object",
                "Promise", "RegExp", "Set", "String", "WeakMap", "WeakSet", "console", "document",
                "globalThis", "window",
            ]
        case .python:
            return [
                "Exception", "False", "None", "True", "bool", "bytes", "dict", "float", "int",
                "len", "list", "object", "open", "print", "range", "set", "str", "tuple", "type",
            ]
        case .cFamily:
            return ["false", "nullptr", "true"]
        case .go:
            return [
                "append", "bool", "byte", "cap", "close", "complex64", "complex128", "copy",
                "delete", "error", "float32", "float64", "int", "int8", "int16", "int32", "int64",
                "len", "make", "new", "panic", "print", "println", "recover", "rune", "string",
                "uint", "uint8", "uint16", "uint32", "uint64", "uintptr",
            ]
        case .shell:
            return [
                "case", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if",
                "in", "select", "then", "time", "until", "while",
            ]
        case .json:
            return ["false", "null", "true"]
        case .yaml:
            return ["false", "null", "true", "yes", "no", "on", "off"]
        case .toml:
            return ["false", "inf", "nan", "true"]
        case .css:
            return ["inherit", "initial", "none", "revert", "unset"]
        case .sql:
            return ["count", "max", "min", "sum"]
        case .html, .markdown, .ruby, .php, .lua, .diff, .plain:
            return []
        }
    }

    var lineComments: [String] {
        switch self {
        case .swift, .rust, .javascript, .typescript, .cFamily, .go:
            return ["//"]
        case .python, .shell, .yaml, .toml, .ruby:
            return ["#"]
        case .php:
            return ["//", "#"]
        case .sql, .lua:
            return ["--"]
        case .json, .html, .css, .markdown, .diff, .plain:
            return []
        }
    }

    var nestedBlockComments: Bool {
        self == .swift || self == .rust
    }

    var blockComments: [(String, String)] {
        switch self {
        case .swift, .rust, .javascript, .typescript, .cFamily, .css, .php:
            return [("/*", "*/")]
        case .html:
            return [("<!--", "-->")]
        case .python:
            return [("\"\"\"", "\"\"\""), ("'''", "'''")]
        default:
            return []
        }
    }

    var extensions: Set<String> {
        switch self {
        case .swift: return ["swift"]
        case .rust: return ["rs"]
        case .javascript: return ["js", "jsx", "mjs", "cjs"]
        case .typescript: return ["ts", "tsx", "mts", "cts"]
        case .python: return ["py", "pyw"]
        case .cFamily: return ["c", "h", "cc", "cpp", "cxx", "hpp", "hxx", "cs", "java", "kt", "kts", "m", "mm"]
        case .go: return ["go"]
        case .shell: return ["sh", "bash", "zsh", "fish"]
        case .json: return ["json", "jsonc"]
        case .yaml: return ["yaml", "yml"]
        case .toml: return ["toml", "ini"]
        case .html: return ["html", "htm", "xml", "svg"]
        case .css: return ["css", "scss", "sass", "less"]
        case .sql: return ["sql"]
        case .markdown: return ["md", "markdown", "mdx"]
        case .ruby: return ["rb", "rake", "gemspec"]
        case .php: return ["php", "php3", "php4", "php5", "phtml"]
        case .lua: return ["lua"]
        case .diff: return ["diff", "patch"]
        case .plain: return []
        }
    }

    var supportsDefinitionNavigation: Bool {
        switch self {
        case .swift, .rust, .javascript, .typescript, .python, .cFamily, .go, .shell,
             .sql, .ruby, .php, .lua:
            return true
        case .json, .yaml, .toml, .html, .css, .markdown, .diff, .plain:
            return false
        }
    }

    var ignoresCase: Bool { self == .sql }
}

enum KiteCodeSyntaxHighlighter {
    static func tokens(in source: String, language: String) -> [KiteCodeToken] {
        guard !source.isEmpty else { return [] }
        let family = KiteCodeLanguageFamily(language: language)
        if family == .markdown {
            return markdownTokens(in: source)
        }
        if family == .diff {
            return diffTokens(in: source)
        }

        let text = source as NSString
        let length = text.length
        guard length <= 1_500_000 else { return [] }
        var protected = [Bool](repeating: false, count: length)
        var tokens: [KiteCodeToken] = []

        func mark(_ range: NSRange, kind: KiteCodeTokenKind) {
            guard range.location >= 0, range.length > 0, NSMaxRange(range) <= length else { return }
            tokens.append(KiteCodeToken(location: range.location, length: range.length, kind: kind))
            let end = NSMaxRange(range)
            var index = range.location
            while index < end {
                protected[index] = true
                index += 1
            }
        }

        func marker(_ value: String, at index: Int) -> Bool {
            let markerLength = (value as NSString).length
            guard index + markerLength <= length else { return false }
            return text.substring(with: NSRange(location: index, length: markerLength)) == value
        }

        var index = 0
        while index < length {
            if let marker = family.lineComments.first(where: { marker($0, at: index) }) {
                let start = index
                index += (marker as NSString).length
                while index < length, text.character(at: index) != 10, text.character(at: index) != 13 {
                    index += 1
                }
                mark(NSRange(location: start, length: index - start), kind: .comment)
                continue
            }

            if let pair = family.blockComments.first(where: { marker($0.0, at: index) }) {
                let start = index
                let openLength = (pair.0 as NSString).length
                let closeLength = (pair.1 as NSString).length
                index += openLength
                var depth = 1
                while index < length, depth > 0 {
                    if family.nestedBlockComments, marker(pair.0, at: index) {
                        depth += 1
                        index += openLength
                    } else if marker(pair.1, at: index) {
                        depth -= 1
                        index += closeLength
                    } else {
                        index += 1
                    }
                }
                mark(NSRange(location: start, length: index - start), kind: pair.0.contains("\"") ? .string : .comment)
                continue
            }

            let character = text.character(at: index)
            if character == 34 || character == 39 || character == 96 {
                let start = index
                let triple = index + 2 < length
                    && text.character(at: index + 1) == character
                    && text.character(at: index + 2) == character
                let delimiterLength = triple ? 3 : 1
                index += delimiterLength
                while index < length {
                    if text.character(at: index) == 92 {
                        index = min(length, index + 2)
                        continue
                    }
                    if triple,
                       index + 2 < length,
                       text.character(at: index) == character,
                       text.character(at: index + 1) == character,
                       text.character(at: index + 2) == character {
                        index += 3
                        break
                    }
                    if !triple, text.character(at: index) == character {
                        index += 1
                        break
                    }
                    if !triple, character != 96,
                       text.character(at: index) == 10 || text.character(at: index) == 13 {
                        break
                    }
                    index += 1
                }
                mark(NSRange(location: start, length: index - start), kind: .string)
                continue
            }

            if family == .html, character == 60 {
                var nameStart = index + 1
                if nameStart < length, text.character(at: nameStart) == 47 { nameStart += 1 }
                var nameEnd = nameStart
                while nameEnd < length,
                      isIdentifierContinue(text.character(at: nameEnd))
                        || text.character(at: nameEnd) == 45
                        || text.character(at: nameEnd) == 58 {
                    nameEnd += 1
                }
                if nameEnd > nameStart {
                    tokens.append(KiteCodeToken(location: nameStart, length: nameEnd - nameStart, kind: .tag))
                }
                var attributeIndex = nameEnd
                while attributeIndex < length, text.character(at: attributeIndex) != 62 {
                    guard isIdentifierStart(text.character(at: attributeIndex)) else {
                        attributeIndex += 1
                        continue
                    }
                    let attributeStart = attributeIndex
                    attributeIndex += 1
                    while attributeIndex < length,
                          isIdentifierContinue(text.character(at: attributeIndex))
                            || text.character(at: attributeIndex) == 45
                            || text.character(at: attributeIndex) == 58 {
                        attributeIndex += 1
                    }
                    var equalsIndex = attributeIndex
                    while equalsIndex < length, isWhitespace(text.character(at: equalsIndex)) {
                        equalsIndex += 1
                    }
                    if equalsIndex < length, text.character(at: equalsIndex) == 61 {
                        tokens.append(KiteCodeToken(
                            location: attributeStart,
                            length: attributeIndex - attributeStart,
                            kind: .attribute
                        ))
                    }
                }
            }

            index += 1
        }

        index = 0
        while index < length {
            if protected[index] {
                index += 1
                continue
            }
            let character = text.character(at: index)
            if character >= 48, character <= 57 {
                let start = index
                index += 1
                while index < length {
                    let next = text.character(at: index)
                    if isIdentifierContinue(next) || next == 46 || next == 95 || next == 43 || next == 45 {
                        index += 1
                    } else {
                        break
                    }
                }
                tokens.append(KiteCodeToken(location: start, length: index - start, kind: .number))
                continue
            }

            if isIdentifierStart(character) {
                let start = index
                index += 1
                while index < length, isIdentifierContinue(text.character(at: index)) {
                    index += 1
                }
                let word = text.substring(with: NSRange(location: start, length: index - start))
                var next = index
                while next < length, isWhitespace(text.character(at: next)) { next += 1 }
                let previous = start > 0 ? text.character(at: start - 1) : 0
                let nextCharacter = next < length ? text.character(at: next) : 0
                let lowered = word.lowercased()
                let keywordValue = family.ignoresCase ? lowered : word
                let isKeyword = family.keywords.contains(keywordValue)
                let isBuiltin = family.builtins.contains(keywordValue)
                let kind: KiteCodeTokenKind?
                if previous == 64 {
                    kind = .decorator
                } else if isKeyword {
                    kind = .keyword
                } else if isBuiltin {
                    kind = .builtin
                } else if nextCharacter == 40 {
                    kind = .function
                } else if let first = word.unicodeScalars.first, CharacterSet.uppercaseLetters.contains(first) {
                    kind = .type
                } else if (family == .json || family == .yaml || family == .toml || family == .css),
                          nextCharacter == 58 || nextCharacter == 61 {
                    kind = .property
                } else {
                    kind = nil
                }
                if let kind {
                    tokens.append(KiteCodeToken(location: start, length: index - start, kind: kind))
                }
                continue
            }
            index += 1
        }

        return merged(tokens)
    }

    private static func markdownTokens(in source: String) -> [KiteCodeToken] {
        let text = source as NSString
        var tokens: [KiteCodeToken] = []
        var location = 0
        var inFence = false
        while location < text.length {
            let lineRange = text.lineRange(for: NSRange(location: location, length: 0))
            let rawLine = text.substring(with: lineRange)
            let line = rawLine.trimmingCharacters(in: .newlines)
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                inFence.toggle()
                tokens.append(KiteCodeToken(location: lineRange.location, length: (line as NSString).length, kind: .keyword))
            } else if inFence {
                tokens.append(KiteCodeToken(location: lineRange.location, length: (line as NSString).length, kind: .string))
            } else if trimmed.hasPrefix("#") {
                tokens.append(KiteCodeToken(location: lineRange.location, length: (line as NSString).length, kind: .heading))
            } else {
                tokens.append(contentsOf: regexTokens(
                    in: line,
                    pattern: "`[^`]+`",
                    kind: .string,
                    offset: lineRange.location
                ))
                tokens.append(contentsOf: regexTokens(
                    in: line,
                    pattern: "\\[[^\\]]+\\]\\([^\\)]+\\)",
                    kind: .link,
                    offset: lineRange.location
                ))
                tokens.append(contentsOf: regexTokens(
                    in: line,
                    pattern: "(\\*\\*|__)[^\\n]+?(\\*\\*|__)",
                    kind: .emphasis,
                    offset: lineRange.location
                ))
                tokens.append(contentsOf: regexTokens(
                    in: line,
                    pattern: "(?<!\\*)\\*[^*\\n]+\\*(?!\\*)",
                    kind: .emphasis,
                    offset: lineRange.location
                ))
            }
            location = NSMaxRange(lineRange)
        }
        return merged(tokens)
    }

    private static func diffTokens(in source: String) -> [KiteCodeToken] {
        let text = source as NSString
        var tokens: [KiteCodeToken] = []
        var location = 0
        while location < text.length {
            let lineRange = text.lineRange(for: NSRange(location: location, length: 0))
            let line = text.substring(with: lineRange)
            if line.hasPrefix("+") && !line.hasPrefix("+++") {
                tokens.append(KiteCodeToken(location: lineRange.location, length: lineRange.length, kind: .inserted))
            } else if line.hasPrefix("-") && !line.hasPrefix("---") {
                tokens.append(KiteCodeToken(location: lineRange.location, length: lineRange.length, kind: .deleted))
            } else if line.hasPrefix("@@") {
                tokens.append(KiteCodeToken(location: lineRange.location, length: lineRange.length, kind: .keyword))
            }
            location = NSMaxRange(lineRange)
        }
        return tokens
    }

    private static func regexTokens(
        in value: String,
        pattern: String,
        kind: KiteCodeTokenKind,
        offset: Int
    ) -> [KiteCodeToken] {
        guard let expression = try? NSRegularExpression(pattern: pattern) else { return [] }
        let range = NSRange(location: 0, length: (value as NSString).length)
        return expression.matches(in: value, range: range).map {
            KiteCodeToken(location: offset + $0.range.location, length: $0.range.length, kind: kind)
        }
    }

    private static func merged(_ tokens: [KiteCodeToken]) -> [KiteCodeToken] {
        let sorted = tokens.sorted {
            if $0.location == $1.location { return $0.length < $1.length }
            return $0.location < $1.location
        }
        var result: [KiteCodeToken] = []
        for token in sorted where token.length > 0 {
            guard let last = result.last else {
                result.append(token)
                continue
            }
            if last.kind == token.kind, NSMaxRange(last.range) == token.location {
                result[result.count - 1] = KiteCodeToken(
                    location: last.location,
                    length: last.length + token.length,
                    kind: last.kind
                )
            } else if NSMaxRange(last.range) <= token.location {
                result.append(token)
            }
        }
        return result
    }
}

enum KiteCodeSymbolLocator {
    static func navigableSymbol(
        in source: String,
        atUTF16Offset offset: Int,
        language: String
    ) -> KiteCodeSymbol? {
        guard KiteCodeLanguageFamily(language: language).supportsDefinitionNavigation,
              let symbol = symbol(in: source, atUTF16Offset: offset) else {
            return nil
        }
        let isLiteral = KiteCodeSyntaxHighlighter.tokens(in: source, language: language).contains {
            ($0.kind == .comment || $0.kind == .string)
                && NSIntersectionRange($0.range, symbol.range).length > 0
        }
        return isLiteral ? nil : symbol
    }

    static func symbol(in source: String, atUTF16Offset rawOffset: Int) -> KiteCodeSymbol? {
        let text = source as NSString
        guard text.length > 0 else { return nil }
        var offset = min(max(rawOffset, 0), text.length)
        if offset == text.length || !isIdentifierContinue(text.character(at: offset)) {
            if offset > 0, isIdentifierContinue(text.character(at: offset - 1)) {
                offset -= 1
            } else {
                return nil
            }
        }
        var start = offset
        var end = offset + 1
        while start > 0, isIdentifierContinue(text.character(at: start - 1)) { start -= 1 }
        while end < text.length, isIdentifierContinue(text.character(at: end)) { end += 1 }
        guard end > start else { return nil }
        let range = NSRange(location: start, length: end - start)
        let name = text.substring(with: range)
        guard !name.isEmpty else { return nil }
        let metrics = KiteCodeTextMetrics(source: source)
        return KiteCodeSymbol(
            name: name,
            range: range,
            line: metrics.line(at: start),
            column: metrics.column(at: start)
        )
    }

    static func ranges(of name: String, in source: String) -> [NSRange] {
        guard !name.isEmpty else { return [] }
        let escaped = NSRegularExpression.escapedPattern(for: name)
        let pattern = "(?<![A-Za-z0-9_$])\(escaped)(?![A-Za-z0-9_$])"
        guard let expression = try? NSRegularExpression(pattern: pattern) else { return [] }
        let range = NSRange(location: 0, length: (source as NSString).length)
        return expression.matches(in: source, range: range).map(\.range)
    }
}

private struct KiteCodeDefinitionCandidate {
    let location: KiteCodeLocation
    let rank: Int
}

enum KiteCodeNavigationResolver {
    private static let statementPrefixes: Set<String> = [
        "await", "break", "case", "catch", "continue", "co_await", "co_return", "co_yield",
        "default", "defer", "delete", "do", "echo", "else", "export", "for", "go", "goto",
        "if", "import", "in", "lock", "new", "not", "of", "or", "print", "puts", "raise",
        "return", "select", "sizeof", "switch", "then", "throw", "try", "typeof", "using",
        "when", "while", "yield",
    ]

    static func definitions(
        of name: String,
        in source: String,
        path: String,
        language: String,
        repositoryRoot: String,
        cursorLine: Int
    ) -> [KiteCodeLocation] {
        guard !name.isEmpty else { return [] }
        let family = KiteCodeLanguageFamily(language: language)
        let canonicalPath = canonical(path)
        var candidates = rankedDefinitions(
            of: name,
            in: source,
            path: canonicalPath,
            family: family,
            rankBase: 0
        )
        if candidates.isEmpty {
            candidates.append(contentsOf: projectDefinitions(
                of: name,
                language: family,
                currentPath: canonicalPath,
                repositoryRoot: repositoryRoot
            ))
        }

        var seen: Set<String> = []
        return candidates
            .sorted { left, right in
                if left.rank != right.rank { return left.rank < right.rank }
                let leftSame = canonical(left.location.path) == canonicalPath
                let rightSame = canonical(right.location.path) == canonicalPath
                if leftSame != rightSame { return leftSame }
                if left.location.path != right.location.path {
                    return pathDistance(left.location.path, from: canonicalPath)
                        < pathDistance(right.location.path, from: canonicalPath)
                }
                let leftDistance = abs(left.location.line - max(cursorLine, 1))
                let rightDistance = abs(right.location.line - max(cursorLine, 1))
                if leftDistance != rightDistance { return leftDistance < rightDistance }
                return left.location.column < right.location.column
            }
            .compactMap { candidate in
                seen.insert(candidate.location.id).inserted ? candidate.location : nil
            }
    }

    static func definitions(
        of name: String,
        in source: String,
        path: String,
        language: String
    ) -> [KiteCodeLocation] {
        rankedDefinitions(
            of: name,
            in: source,
            path: path,
            family: KiteCodeLanguageFamily(language: language),
            rankBase: 0
        ).map(\.location)
    }

    private static func rankedDefinitions(
        of name: String,
        in source: String,
        path: String,
        family: KiteCodeLanguageFamily,
        rankBase: Int
    ) -> [KiteCodeDefinitionCandidate] {
        guard family.supportsDefinitionNavigation else { return [] }
        let escaped = NSRegularExpression.escapedPattern(for: name)
        let typeKeywords = [
            "actor", "class", "enum", "extension", "impl", "interface", "namespace", "object",
            "protocol", "record", "struct", "trait", "type", "typealias",
        ]
        let functionKeywords = ["def", "fn", "func", "function", "macro_rules"]
        let bindingKeywords = ["const", "let", "static", "var"]
        let keywordTypes = typeKeywords.joined(separator: "|")
        let keywordFunctions = functionKeywords.joined(separator: "|")
        let keywordBindings = bindingKeywords.joined(separator: "|")
        var patterns: [(String, Int)] = [
            (
                "\\b(?:\(keywordTypes))\\s+(?:\\([^\\n)]*\\)\\s*)?(\(escaped))\\b",
                rankBase
            ),
            (
                "\\b(?:\(keywordFunctions))!?\\s+(?:\\([^\\n)]*\\)\\s*)?(\(escaped))\\b",
                rankBase + 1
            ),
            (
                "(?m)^\\s*(?:export\\s+)?(?:default\\s+)?(?:\(keywordBindings))\\s+(\(escaped))\\b",
                rankBase + 2
            ),
            (
                "(?m)^\\s*(?:[A-Za-z_][A-Za-z0-9_<>\\[\\],.?*&:]*\\s+)+[*&]*(\(escaped))\\s*\\(",
                rankBase + 2
            ),
            (
                "(?m)^\\s*(?:export\\s+)?(?:default\\s+)?(?:const|let|var)\\s+(\(escaped))\\s*=\\s*(?:async\\s+)?(?:function\\b|\\([^\\n)]*\\)|[A-Za-z_$][A-Za-z0-9_$]*)\\s*(?:=>)?",
                rankBase + 3
            ),
            (
                "(?m)^\\s*(\(escaped))\\s*(?::[^=\\n]+)?(?:=|:=)",
                rankBase + 4
            ),
        ]
        if family == .go {
            patterns.append((
                "\\bfunc\\s+(?:\\([^\\n)]*\\)\\s*)?(\(escaped))\\s*\\(",
                rankBase + 1
            ))
        }

        let text = source as NSString
        let metrics = KiteCodeTextMetrics(source: source)
        let ignoredRanges = KiteCodeSyntaxHighlighter.tokens(in: source, language: family.rawValue)
            .filter { $0.kind == .comment || $0.kind == .string }
            .map(\.range)
        var results: [KiteCodeDefinitionCandidate] = []
        for (pattern, rank) in patterns {
            let options: NSRegularExpression.Options = family.ignoresCase ? [.caseInsensitive] : []
            guard let expression = try? NSRegularExpression(pattern: pattern, options: options) else { continue }
            for match in expression.matches(in: source, range: NSRange(location: 0, length: text.length)) {
                let capture = match.range(at: 1)
                guard capture.location != NSNotFound, capture.length > 0 else { continue }
                guard !ignoredRanges.contains(where: {
                    NSIntersectionRange($0, capture).length > 0
                }) else {
                    continue
                }
                let prefix = text.substring(to: capture.location)
                let previousWord = prefix
                    .split(whereSeparator: { !$0.isLetter && !$0.isNumber && $0 != "_" })
                    .last
                    .map(String.init)?
                    .lowercased()
                if let previousWord, statementPrefixes.contains(previousWord) {
                    continue
                }
                let line = metrics.line(at: capture.location)
                let lineRange = text.lineRange(for: NSRange(location: capture.location, length: 0))
                let lineText = text.substring(with: lineRange).trimmingCharacters(in: .newlines)
                results.append(KiteCodeDefinitionCandidate(
                    location: KiteCodeLocation(
                        path: path,
                        line: line,
                        column: metrics.column(at: capture.location),
                        length: capture.length,
                        name: name,
                        preview: compactPreview(lineText)
                    ),
                    rank: rank
                ))
            }
        }
        return results.sorted {
            if $0.rank != $1.rank { return $0.rank < $1.rank }
            if $0.location.line != $1.location.line { return $0.location.line < $1.location.line }
            return $0.location.column < $1.location.column
        }
    }

    private static func projectDefinitions(
        of name: String,
        language: KiteCodeLanguageFamily,
        currentPath: String,
        repositoryRoot: String
    ) -> [KiteCodeDefinitionCandidate] {
        let extensions = language.extensions
        guard !extensions.isEmpty else { return [] }
        let root = canonical(repositoryRoot.isEmpty
            ? (currentPath as NSString).deletingLastPathComponent
            : repositoryRoot)
        guard !root.isEmpty else { return [] }
        let skippedDirectories: Set<String> = [
            ".git", ".build", ".swiftpm", "build", "target", "node_modules", "dist",
            "DerivedData", "Pods", "vendor", ".next", ".cache",
        ]
        let keys: [URLResourceKey] = [.isDirectoryKey, .isRegularFileKey, .fileSizeKey]
        guard let enumerator = FileManager.default.enumerator(
            at: URL(fileURLWithPath: root, isDirectory: true),
            includingPropertiesForKeys: keys,
            options: [.skipsHiddenFiles, .skipsPackageDescendants]
        ) else { return [] }

        var paths: [String] = []
        var totalBytes = 0
        while let url = enumerator.nextObject() as? URL {
            let values = try? url.resourceValues(forKeys: Set(keys))
            if values?.isDirectory == true {
                if skippedDirectories.contains(url.lastPathComponent) {
                    enumerator.skipDescendants()
                }
                continue
            }
            guard values?.isRegularFile == true,
                  extensions.contains(url.pathExtension.lowercased()),
                  canonical(url.path) != currentPath else {
                continue
            }
            let size = values?.fileSize ?? 0
            guard size <= 750_000, totalBytes + size <= 8_000_000 else { continue }
            totalBytes += size
            paths.append(url.path)
            if paths.count >= 2_000 { break }
        }

        var results: [KiteCodeDefinitionCandidate] = []
        for path in paths {
            guard let source = try? String(contentsOfFile: path, encoding: .utf8) else { continue }
            results.append(contentsOf: rankedDefinitions(
                of: name,
                in: source,
                path: canonical(path),
                family: language,
                rankBase: 20
            ))
            if results.count >= 20 { break }
        }
        return results
    }

    private static func pathDistance(_ candidate: String, from current: String) -> Int {
        let currentParts = URL(fileURLWithPath: current).deletingLastPathComponent().pathComponents
        let candidateParts = URL(fileURLWithPath: candidate).deletingLastPathComponent().pathComponents
        var common = 0
        while common < currentParts.count,
              common < candidateParts.count,
              currentParts[common] == candidateParts[common] {
            common += 1
        }
        return currentParts.count + candidateParts.count - common * 2
    }

    private static func compactPreview(_ line: String) -> String {
        let value = line
            .split(whereSeparator: \.isWhitespace)
            .joined(separator: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return value.count > 160 ? String(value.prefix(157)) + "..." : value
    }

    private static func canonical(_ path: String) -> String {
        URL(fileURLWithPath: path).standardizedFileURL.resolvingSymlinksInPath().path
    }
}

private struct KiteCodeTextMetrics {
    let lineStarts: [Int]

    init(source: String) {
        let text = source as NSString
        var starts = [0]
        var index = 0
        while index < text.length {
            let character = text.character(at: index)
            if character == 10 || (character == 13 && (index + 1 >= text.length || text.character(at: index + 1) != 10)) {
                starts.append(index + 1)
            }
            index += 1
        }
        lineStarts = starts
    }

    func line(at location: Int) -> Int {
        guard !lineStarts.isEmpty else { return 1 }
        var low = 0
        var high = lineStarts.count
        while low < high {
            let mid = (low + high) / 2
            if lineStarts[mid] <= location {
                low = mid + 1
            } else {
                high = mid
            }
        }
        return max(low, 1)
    }

    func column(at location: Int) -> Int {
        let line = line(at: location)
        return location - lineStarts[max(0, line - 1)] + 1
    }
}

@MainActor
enum KiteCodeSyntaxRenderer {
    static func apply(tokens: [KiteCodeToken], to textView: NSTextView) {
        guard let storage = textView.textStorage else { return }
        let fullRange = NSRange(location: 0, length: storage.length)
        let font = textView.font ?? .monospacedSystemFont(ofSize: 13.5, weight: .regular)
        textView.undoManager?.disableUndoRegistration()
        storage.beginEditing()
        if fullRange.length > 0 {
            storage.addAttribute(.font, value: font, range: fullRange)
            storage.addAttribute(.foregroundColor, value: NSColor.labelColor, range: fullRange)
        }
        for token in tokens {
            guard NSMaxRange(token.range) <= storage.length else { continue }
            storage.addAttribute(.foregroundColor, value: color(for: token.kind), range: token.range)
        }
        storage.endEditing()
        textView.undoManager?.enableUndoRegistration()
        textView.typingAttributes = [
            .font: font,
            .foregroundColor: NSColor.labelColor,
        ]
    }

    static func highlightOccurrences(of name: String, in textView: NSTextView) {
        guard let storage = textView.textStorage else { return }
        let fullRange = NSRange(location: 0, length: storage.length)
        storage.beginEditing()
        if fullRange.length > 0 {
            storage.removeAttribute(.backgroundColor, range: fullRange)
        }
        if !name.isEmpty {
            let accent = NSColor.controlAccentColor.withAlphaComponent(0.12)
            for range in KiteCodeSymbolLocator.ranges(of: name, in: textView.string) {
                guard NSMaxRange(range) <= storage.length else { continue }
                storage.addAttribute(.backgroundColor, value: accent, range: range)
            }
        }
        storage.endEditing()
    }

    private static func color(for kind: KiteCodeTokenKind) -> NSColor {
        switch kind {
        case .keyword: return .systemPurple
        case .builtin: return .systemIndigo
        case .type, .tag: return .systemTeal
        case .string: return .systemRed
        case .number: return .systemOrange
        case .comment: return .secondaryLabelColor
        case .function: return .systemBlue
        case .property, .inserted: return .systemGreen
        case .attribute: return .systemBrown
        case .decorator, .heading, .emphasis: return .systemPink
        case .link: return .linkColor
        case .deleted: return .systemRed
        }
    }
}

@MainActor
final class KiteCodeTextView: NSTextView {
    var onCommandClick: ((Int) -> Void)?
    var onGoToDefinition: ((Int) -> Void)?
    private var commandTrackingArea: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let commandTrackingArea {
            removeTrackingArea(commandTrackingArea)
        }
        let area = NSTrackingArea(
            rect: .zero,
            options: [.activeInKeyWindow, .inVisibleRect, .mouseMoved, .cursorUpdate],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(area)
        commandTrackingArea = area
    }

    override func mouseMoved(with event: NSEvent) {
        if event.modifierFlags.intersection(.deviceIndependentFlagsMask).contains(.command),
           let index = characterIndex(at: event),
           KiteCodeSymbolLocator.symbol(in: string, atUTF16Offset: index) != nil {
            NSCursor.pointingHand.set()
        } else {
            NSCursor.iBeam.set()
        }
        super.mouseMoved(with: event)
    }

    override func mouseDown(with event: NSEvent) {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let target = characterIndex(at: event)
        super.mouseDown(with: event)
        if flags.contains(.command), let target {
            onCommandClick?(target)
        }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = super.menu(for: event) ?? NSMenu()
        guard menu.items.first?.title != "跳转到定义" else { return menu }
        let item = NSMenuItem(
            title: "跳转到定义",
            action: #selector(goToDefinitionFromMenu(_:)),
            keyEquivalent: ""
        )
        item.target = self
        let target = characterIndex(at: event) ?? selectedRange().location
        item.isEnabled = KiteCodeSymbolLocator.symbol(in: string, atUTF16Offset: target) != nil
        menu.insertItem(item, at: 0)
        menu.insertItem(.separator(), at: 1)
        return menu
    }

    @objc private func goToDefinitionFromMenu(_ sender: Any?) {
        onGoToDefinition?(selectedRange().location)
    }

    private func characterIndex(at event: NSEvent) -> Int? {
        guard let layoutManager, let textContainer else { return nil }
        let pointInView = convert(event.locationInWindow, from: nil)
        let containerPoint = NSPoint(
            x: pointInView.x - textContainerOrigin.x,
            y: pointInView.y - textContainerOrigin.y
        )
        var fraction: CGFloat = 0
        let glyphIndex = layoutManager.glyphIndex(
            for: containerPoint,
            in: textContainer,
            fractionOfDistanceThroughGlyph: &fraction
        )
        guard glyphIndex < layoutManager.numberOfGlyphs else { return nil }
        return layoutManager.characterIndexForGlyph(at: glyphIndex)
    }
}

private func isIdentifierStart(_ character: unichar) -> Bool {
    if character == 95 || character == 36 { return true }
    guard let scalar = UnicodeScalar(character) else { return false }
    return CharacterSet.letters.contains(scalar)
}

private func isIdentifierContinue(_ character: unichar) -> Bool {
    if isIdentifierStart(character) { return true }
    return character >= 48 && character <= 57
}

private func isWhitespace(_ character: unichar) -> Bool {
    character == 32 || character == 9 || character == 10 || character == 13
}
