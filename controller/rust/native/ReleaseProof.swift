import AppKit

// Reopens the saved native document through the local Rust application's
// read-only path. The viewer does not hold execution authority.
struct Document: Decodable {
    let app_id: String
    let document_id: String
    let revision: Int64
    let title: String
    let body: String
    let state: String
}

struct Response: Decodable {
    let ok: Bool
    let result: Document?
}

struct ViewerError: Error, CustomStringConvertible {
    let description: String
}

func readDocument(executable: String, workspace: String) throws -> Document {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: executable)
    process.arguments = ["--workspace", workspace]
    let input = Pipe()
    let output = Pipe()
    process.standardInput = input
    process.standardOutput = output
    try process.run()
    try input.fileHandleForWriting.write(contentsOf: Data(#"{"command":"observe"}"#.utf8))
    try input.fileHandleForWriting.close()
    let data = output.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    let response = try JSONDecoder().decode(Response.self, from: data)
    guard process.terminationStatus == 0, response.ok, let document = response.result else {
        throw ViewerError(description: "Unable to reopen the release proof.")
    }
    return document
}

@MainActor
final class ProofView: NSView {
    var fields: [NSTextField] = []

    init(document: Document) {
        super.init(frame: NSRect(x: 0, y: 0, width: 720, height: 350))
        wantsLayer = true
        layer?.backgroundColor = NSColor.windowBackgroundColor.cgColor
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilityIdentifier("release-proof")
        addLabel(document.title, id: "proof-title", y: 265, font: .boldSystemFont(ofSize: 35))
        addLabel(document.body, id: "proof-body", y: 190, font: .systemFont(ofSize: 22))
        addLabel("State  \(document.state)", id: "proof-state", y: 101, font: .boldSystemFont(ofSize: 23))
        addLabel("Revision  \(document.revision)", id: "proof-revision", y: 49, font: .monospacedDigitSystemFont(ofSize: 21, weight: .regular))
        setAccessibilityChildren(fields)
    }

    required init?(coder: NSCoder) {
        return nil
    }

    func addLabel(_ text: String, id: String, y: Double, font: NSFont) {
        let label = NSTextField(wrappingLabelWithString: text)
        label.frame = NSRect(x: 40, y: y, width: 632, height: 66)
        label.font = font
        label.textColor = .labelColor
        label.setAccessibilityElement(true)
        label.setAccessibilityRole(.staticText)
        label.setAccessibilityIdentifier(id)
        label.setAccessibilityLabel(text)
        addSubview(label)
        fields.append(label)
    }

    func saveCapture(path: String, document: Document) throws {
        layoutSubtreeIfNeeded()
        guard let bitmap = bitmapImageRepForCachingDisplay(in: bounds) else {
            throw ViewerError(description: "Unable to capture the native document view.")
        }
        cacheDisplay(in: bounds, to: bitmap)
        guard let png = bitmap.representation(using: .png, properties: [:]) else {
            throw ViewerError(description: "Unable to encode the document capture.")
        }
        try png.write(to: URL(fileURLWithPath: path), options: .withoutOverwriting)

        let elements = fields.map { label in
            [
                "id": label.accessibilityIdentifier(),
                "role": label.accessibilityRole()?.rawValue ?? "",
                "label": label.accessibilityLabel() ?? ""
            ]
        }
        let captured: [String: Any] = [
            "app_id": document.app_id, "document_id": document.document_id,
            "revision": document.revision, "captured_at_ms": Int64(Date().timeIntervalSince1970 * 1000),
            "elements": elements
        ]
        let data = try JSONSerialization.data(withJSONObject: captured, options: [.sortedKeys])
        FileHandle.standardOutput.write(data + Data([10]))
    }
}

@MainActor
func launch() throws {
    let args = CommandLine.arguments
    guard args.count == 3 || (args.count == 5 && args[3] == "--capture") else {
        throw ViewerError(description: "Usage: ReleaseProof DOCUMENT_CLI WORKSPACE [--capture PNG]")
    }
    let app = NSApplication.shared
    let document = try readDocument(executable: args[1], workspace: args[2])
    let view = ProofView(document: document)
    let window = NSWindow(contentRect: view.bounds, styleMask: [.titled, .closable], backing: .buffered, defer: false)
    window.title = document.title
    window.contentView = view
    if args.count == 5 {
        window.displayIfNeeded()
        try view.saveCapture(path: args[4], document: document)
    } else {
        app.setActivationPolicy(.regular)
        window.center()
        window.makeKeyAndOrderFront(nil)
        app.activate()
        app.run()
    }
}

@main
struct ReleaseProof {
    @MainActor
    static func main() {
        do {
            try launch()
        } catch {
            FileHandle.standardError.write(Data("\(error)\n".utf8))
            exit(1)
        }
    }
}
