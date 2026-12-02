import Foundation

func canonicalKiteRepositoryRoot(_ path: String) -> String {
    URL(fileURLWithPath: path)
        .standardizedFileURL
        .resolvingSymlinksInPath()
        .path
}

@MainActor
final class KiteRepositoryInstanceRegistry<Value: AnyObject> {
    private var instances: [String: Value] = [:]

    var count: Int { instances.count }

    func instance(for repositoryRoot: String, create: () -> Value) -> Value {
        let key = canonicalKiteRepositoryRoot(repositoryRoot)
        if let existing = instances[key] {
            return existing
        }
        let value = create()
        instances[key] = value
        return value
    }

    func existingInstance(for repositoryRoot: String) -> Value? {
        instances[canonicalKiteRepositoryRoot(repositoryRoot)]
    }
}
