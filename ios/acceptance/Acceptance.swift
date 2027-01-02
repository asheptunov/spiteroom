import XCTest
import Vision

/// egui currently exposes a single accessibility view on iPad. Locate actual
/// painted labels with on-device OCR and assert observable output after taps.
final class Acceptance: XCTestCase {
    private let app = XCUIApplication(bundleIdentifier: "dev.spiteroom.ios.acceptance.synthetic")
    private let coast = "Synthetic Coast.dng"
    private let hills = "Synthetic Hills.dng"

    struct Text {
        let value: String
        let rect: CGRect // top-left normalized screen coordinates
        var center: CGPoint { CGPoint(x: rect.midX, y: rect.midY) }
    }

    struct Screen {
        let screenshot: XCUIScreenshot
        let text: [Text]

        init() throws {
            screenshot = XCUIScreen.main.screenshot()
            let request = VNRecognizeTextRequest()
            request.recognitionLevel = .accurate
            request.recognitionLanguages = ["en-US"]
            request.usesLanguageCorrection = false
            let image = try XCTUnwrap(screenshot.image.cgImage)
            try VNImageRequestHandler(cgImage: image).perform([request])
            text = (request.results ?? []).compactMap { result in
                guard let candidate = result.topCandidates(1).first else { return nil }
                let box = result.boundingBox
                return Text(value: candidate.string, rect: CGRect(x: box.minX, y: 1-box.maxY,
                                                                    width: box.width, height: box.height))
            }
        }

        func named(_ name: String) -> Text? {
            text.first { $0.value.caseInsensitiveCompare(name) == .orderedSame }
        }

        /// Photo info uses 44-point rating buttons with 8-point spacing.
        /// Anchor the six positions to the recognized Clear button and validate
        /// the painted digits across the same row before interpreting the fill.
        func ratingButtons() -> [CGPoint]? {
            guard let clear = named("Clear"), named("Photo info") != nil,
                  let image = screenshot.image.cgImage, image.width == 1640, image.height == 2360 else { return nil }
            let row = text.filter { line in
                abs(line.center.y - clear.center.y) < 0.008 && line.center.x > clear.center.x
            }.map(\.value).joined(separator: " ")
            // OCR may omit some small star glyphs when a button is selected.
            // At least three recognized digits anchor this known six-button row.
            guard (1...5).filter({ row.contains(String($0)) }).count >= 3 else { return nil }
            return (0...5).map { index in
                CGPoint(x: clear.center.x + CGFloat(index) * 52 / 820, y: clear.center.y)
            }
        }

        func selectedRating() -> Int? {
            guard let buttons = ratingButtons(), let image = screenshot.image.cgImage else { return nil }
            let fills = buttons.compactMap { button -> UInt8? in
                // Blank 5px patch 12 points above each glyph, inside its pill.
                let patch = CGRect(x: button.x * CGFloat(image.width) - 2,
                                   y: button.y * CGFloat(image.height) - 24 - 2, width: 5, height: 5)
                guard let crop = image.cropping(to: patch) else { return nil }
                var brightness: UInt8 = 0
                let sampled = withUnsafeMutableBytes(of: &brightness) { bytes in
                    guard let context = CGContext(data: bytes.baseAddress, width: 1, height: 1,
                        bitsPerComponent: 8, bytesPerRow: 1, space: CGColorSpaceCreateDeviceGray(),
                        bitmapInfo: CGImageAlphaInfo.none.rawValue) else { return false }
                    context.draw(crop, in: CGRect(x: 0, y: 0, width: 1, height: 1))
                    return true
                }
                return sampled ? brightness : nil
            }
            guard fills.count == 6, let selected = fills.indices.max(by: { fills[$0] < fills[$1] }),
                fills.indices.filter({ $0 != selected }).allSatisfy({ Int(fills[selected]) - Int(fills[$0]) > 24 })
            else { return nil }
            return selected
        }

        func rating(_ name: String, stars: Int) -> Bool {
            guard let title = named(name) else { return false }
            // Grid paints rating and flag centered 23 points below filename.
            return text.contains { line in
                abs(line.center.x - title.center.x) < 0.065 &&
                    (0.005...0.036).contains(line.center.y - title.center.y) &&
                    line.value.first == Character(String(stars)) && line.value.lowercased().contains("no flag")
            }
        }
    }

    override func setUpWithError() throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    private func openApp() {
        app.launchArguments = ["--catalog-fixture"]
        app.launch()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 15))
    }

    private func waitFor(_ description: String, _ condition: (Screen) -> Bool) throws -> Screen {
        let deadline = Date().addingTimeInterval(15)
        var screen = try Screen()
        while !condition(screen) && Date() < deadline {
            Thread.sleep(forTimeInterval: 0.4)
            screen = try Screen()
        }
        if !condition(screen) {
            capture("failure-\(description)", screen)
            XCTFail("Expected \(description); recognized \(screen.text.map(\.value))")
        }
        return screen
    }

    private func capture(_ name: String, _ screen: Screen) {
        let attachment = XCTAttachment(screenshot: screen.screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        var record: [String: Any] = ["checkpoint": name,
            "text": screen.text.map { ["label": $0.value, "x": $0.center.x, "y": $0.center.y] }]
        if let rating = screen.selectedRating() { record["selected_rating"] = rating }
        let data = try! JSONSerialization.data(withJSONObject: record, options: [.sortedKeys])
        print("ACCEPTANCE \(String(decoding: data, as: UTF8.self))")
    }

    private func tap(_ target: Text) {
        tap(target.center)
    }

    private func tap(_ point: CGPoint) {
        app.coordinate(withNormalizedOffset: CGVector(dx: point.x, dy: point.y)).tap()
    }

    private func tap(_ name: String) throws {
        let screen = try waitFor(name) { $0.named(name) != nil }
        tap(try XCTUnwrap(screen.named(name)))
    }

    private func grid(_ stars: Int, checkpoint: String) throws {
        let screen = try waitFor("grid \(stars) stars") { $0.rating(self.coast, stars: stars) && $0.rating(self.hills, stars: 3) }
        capture(checkpoint, screen)
    }

    private func editorInfo(_ stars: Int, checkpoint: String) throws -> Screen {
        try tap(coast)
        let menu = try waitFor("develop tools") { screen in
            screen.text.contains { $0.value.hasPrefix("Adjust") && $0.center.y < 0.12 }
        }
        tap(try XCTUnwrap(menu.text.first { $0.value.hasPrefix("Adjust") && $0.center.y < 0.12 }))
        try tap("Info")
        _ = try waitFor("photo info for Coast") { $0.named("Photo info") != nil && $0.named(self.coast) != nil }
        try tap("Rating & tags")
        return try editorRating(stars, checkpoint: checkpoint)
    }

    private func editorRating(_ stars: Int, checkpoint: String) throws -> Screen {
        let screen = try waitFor("editor selected rating \(stars)") { $0.selectedRating() == stars }
        capture(checkpoint, screen)
        return screen
    }

    private func returnToGrid() throws {
        try tap("Close")
        try tap("‹ Photos")
    }

    private func changeRating(from old: Int, to new: Int, name: String) throws {
        let info = try editorInfo(old, checkpoint: "editor-before-\(name)")
        let buttons = try XCTUnwrap(info.ratingButtons())
        tap(buttons[new])
        _ = try editorRating(new, checkpoint: "editor-after-\(name)")
        try returnToGrid()
        try grid(new, checkpoint: name)
    }

    func testRatings() throws {
        openApp()
        try grid(0, checkpoint: "initial-grid")
        for stars in 1...5 {
            try changeRating(from: stars - 1, to: stars, name: "grid-\(stars)")
        }
        app.terminate()
    }

    func testReopenAndClear() throws {
        openApp()
        try grid(5, checkpoint: "reopened-grid")
        try changeRating(from: 5, to: 0, name: "cleared-grid")
        app.terminate()
        openApp()
        try grid(0, checkpoint: "reopened-cleared-grid")
        _ = try editorInfo(0, checkpoint: "reopened-cleared-editor")
        app.terminate()
    }
}
