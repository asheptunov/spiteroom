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
            guard let buttons = ratingButtons() else { return nil }
            return selectedButton(buttons)
        }

        func flagButtons() -> [CGPoint]? {
            guard named("Photo info") != nil, let flag = named("Flag") else { return nil }
            let names = ["None", "Pick", "Reject"]
            let points = names.compactMap { name in
                text.first { $0.value == name && abs($0.center.y - flag.center.y) < 0.008 &&
                    $0.center.x > flag.center.x }?.center
            }
            return points.count == names.count ? points : nil
        }

        func selectedFlag() -> String? {
            guard let buttons = flagButtons(), let selected = selectedButton(buttons) else { return nil }
            return ["None", "Pick", "Reject"][selected]
        }

        func editorLabel() -> String? {
            guard named("Photo info") != nil, let label = named("Label") else { return nil }
            let names = ["No label", "Red", "Yellow", "Green", "Blue", "Purple"]
            let matches = text.compactMap { line -> String? in
                guard abs(line.center.y - label.center.y) < 0.008 && line.center.x > label.center.x else { return nil }
                return names.first { $0.caseInsensitiveCompare(line.value) == .orderedSame }
            }
            return matches.count == 1 ? matches[0] : nil
        }

        private func selectedButton(_ buttons: [CGPoint]) -> Int? {
            guard let image = screenshot.image.cgImage else { return nil }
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
            guard fills.count == buttons.count, let selected = fills.indices.max(by: { fills[$0] < fills[$1] }),
                fills.indices.filter({ $0 != selected }).allSatisfy({ Int(fills[selected]) - Int(fills[$0]) > 24 })
            else { return nil }
            return selected
        }

        func caption(_ name: String, stars: Int, flag: String = "No flag") -> Text? {
            guard let title = named(name), named("Photo info") == nil else { return nil }
            // The caption is painted below its own filename, at the tile center.
            let matches = text.filter { line in
                abs(line.center.x - title.center.x) < 0.065 &&
                    (0.005...0.036).contains(line.center.y - title.center.y) &&
                    line.value.first == Character(String(stars)) &&
                    line.value.lowercased().hasSuffix(flag.lowercased())
            }
            return matches.count == 1 ? matches[0] : nil
        }

        func rating(_ name: String, stars: Int) -> Bool {
            caption(name, stars: stars) != nil
        }

        /// Examine the label mark at the left of the tile's metadata line.
        /// The two synthetic tiles are adjacent on the known portrait screen;
        /// their filename centers anchor the cell stride and each badge center.
        func labelMark(_ name: String, neighbor: String, stars: Int, label: String) -> String? {
            guard let title = named(name), let other = named(neighbor),
                  abs(title.center.y - other.center.y) < 0.008,
                  let caption = caption(name, stars: stars),
                  let image = screenshot.image.cgImage, image.width == 1640, image.height == 2360 else { return nil }
            let cellStride = abs(title.center.x - other.center.x) * 820
            guard (180...300).contains(cellStride) else { return nil }
            let center = CGPoint(x: title.center.x * 1640 - cellStride + 34, y: caption.center.y * 2360)
            let patch = CGRect(x: center.x - 10, y: center.y - 10, width: 20, height: 20)
            guard let crop = image.cropping(to: patch) else { return nil }
            let colors: [String: [Int]] = ["Red": [255, 128, 128], "Yellow": [255, 255, 0],
                "Green": [144, 238, 144], "Blue": [173, 216, 230], "Purple": [206, 148, 255]]
            var pixels = [UInt8](repeating: 0, count: 20 * 20 * 4)
            let sampled = pixels.withUnsafeMutableBytes { bytes in
                guard let context = CGContext(data: bytes.baseAddress, width: 20, height: 20,
                    bitsPerComponent: 8, bytesPerRow: 80, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                    bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return false }
                context.draw(crop, in: CGRect(x: 0, y: 0, width: 20, height: 20))
                return true
            }
            guard sampled else { return nil }
            let rgb = stride(from: 0, to: pixels.count, by: 4).map { offset in
                (0..<3).map { Int(pixels[offset + $0]) }
            }
            let matching = { (color: [Int]) in rgb.filter { pixel in
                zip(pixel, color).allSatisfy { abs($0.0 - $0.1) <= 28 }
            }.count }
            if label == "No label" {
                return colors.values.allSatisfy { matching($0) < 20 } ? "none" : nil
            }
            guard let color = colors[label], matching(color) >= 100,
                  colors.filter({ $0.key != label }).values.allSatisfy({ matching($0) < 40 }) else { return nil }
            // Record the actual dark letter strokes independently of badge color.
            let ink = rgb.map { $0.max()! < 45 ? "#" : "." }.joined()
            guard ink.filter({ $0 == "#" }).count >= 12 else { return nil }
            return ink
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

    private func capture(_ name: String, _ screen: Screen, mark: String? = nil) {
        let attachment = XCTAttachment(screenshot: screen.screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        var record: [String: Any] = ["checkpoint": name,
            "text": screen.text.map { ["label": $0.value, "x": $0.center.x, "y": $0.center.y] }]
        if let rating = screen.selectedRating() { record["selected_rating"] = rating }
        if let flag = screen.selectedFlag() { record["selected_flag"] = flag }
        if let label = screen.editorLabel() { record["selected_label"] = label }
        if let mark { record["label_ink"] = mark }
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

    private func openEditorInfo() throws {
        try tap(coast)
        let menu = try waitFor("develop tools") { screen in
            screen.text.contains { $0.value.hasPrefix("Adjust") && $0.center.y < 0.12 }
        }
        tap(try XCTUnwrap(menu.text.first { $0.value.hasPrefix("Adjust") && $0.center.y < 0.12 }))
        try tap("Info")
        _ = try waitFor("photo info for Coast") { $0.named("Photo info") != nil && $0.named(self.coast) != nil }
        try tap("Rating & tags")
    }

    private func editorInfo(_ stars: Int, checkpoint: String) throws -> Screen {
        try openEditorInfo()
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

    private func flagGrid(_ flag: String, checkpoint: String) throws {
        let screen = try waitFor("grid flag \(flag)") {
            $0.caption(self.coast, stars: 0, flag: flag) != nil && $0.rating(self.hills, stars: 3)
        }
        capture(checkpoint, screen)
    }

    private func editorFlag(_ flag: String, checkpoint: String) throws -> Screen {
        let screen = try waitFor("editor flag \(flag)") {
            $0.selectedFlag() == flag && $0.selectedRating() == 0
        }
        capture(checkpoint, screen)
        return screen
    }

    /// Filter membership must include the intended asset and exclude the other
    /// when the control asset has different metadata. Closing the filter panel
    /// before checking avoids accidentally accepting OCR of menu options.
    private func filter(_ kind: String, value: String, stars: Int, flag: String = "No flag",
                        both: Bool = false, name: String) throws {
        try tap("Filters")
        let panel = try waitFor("open \(kind) filter") { $0.named("Done") != nil &&
            $0.text.filter { $0.value.hasPrefix("\(kind): Any") }.count == 1
        }
        let control = try XCTUnwrap(panel.text.first { $0.value.hasPrefix("\(kind): Any") })
        tap(control)
        try chooseFilterOption(kind, value: value, control: control)
        _ = try waitFor("selected \(kind) filter") { $0.text.contains { $0.value.lowercased().hasPrefix("\(kind): \(value)".lowercased()) } }
        try tap("Done")
        let filtered = try waitFor("filtered \(name) grid") { screen in
            screen.named("Done") == nil && screen.named(both ? "2 of 2 photos" : "1 of 2 photos") != nil &&
                screen.caption(self.coast, stars: stars, flag: flag) != nil &&
                (both ? screen.rating(self.hills, stars: 3) : screen.named(self.hills) == nil)
        }
        capture("filter-\(name)", filtered)
        try tap("Clear filters")
        let restored = try waitFor("restored grid") { screen in
            screen.named("2 photos") != nil && screen.named("Filters") != nil &&
                screen.caption(self.coast, stars: stars, flag: flag) != nil && screen.rating(self.hills, stars: 3)
        }
        capture("unfiltered-\(name)", restored)
    }

    /// The native filter combo shows four of the seven label choices at once.
    /// Use the recognized menu rows to anchor a scroll within the popup, rather
    /// than tapping a coordinate where a hidden option might be expected.
    private func chooseFilterOption(_ kind: String, value: String, control: Text) throws {
        let options = kind == "Flag" ? ["Any flag", "Pick", "Reject", "No flag"] :
            ["Any label", "No label", "Red", "Yellow", "Green", "Blue", "Purple"]
        func visible(in screen: Screen) -> [Text] {
            screen.text.filter { line in
                abs(line.center.x - control.center.x) < 0.09 &&
                    (0.018...0.21).contains(line.center.y - control.center.y) &&
                    options.contains { $0.caseInsensitiveCompare(line.value) == .orderedSame }
            }.sorted { $0.center.y < $1.center.y }
        }
        var menu = try waitFor("\(kind) filter menu") { visible(in: $0).count >= 2 }
        for _ in 0..<3 {
            let rows = visible(in: menu)
            if let target = rows.first(where: { $0.value.caseInsensitiveCompare(value) == .orderedSame }) {
                tap(target)
                return
            }
            let first = try XCTUnwrap(rows.first)
            let last = try XCTUnwrap(rows.last)
            let targetIndex = try XCTUnwrap(options.firstIndex(of: value))
            let lastIndex = try XCTUnwrap(options.firstIndex { $0.caseInsensitiveCompare(last.value) == .orderedSame })
            let forward = targetIndex > lastIndex
            let start = forward ? last.center : first.center
            let end = forward ? first.center : last.center
            let from = app.coordinate(withNormalizedOffset: CGVector(dx: start.x, dy: start.y))
            let to = app.coordinate(withNormalizedOffset: CGVector(dx: start.x, dy: end.y))
            from.press(forDuration: 0.05, thenDragTo: to)
            let previous = rows.map(\.value)
            menu = try waitFor("scrolled \(kind) menu") { visible(in: $0).count >= 2 && visible(in: $0).map(\.value) != previous }
        }
        capture("failure-filter-option-\(value)", menu)
        XCTFail("Could not find filter option \(value) in \(kind) menu")
    }

    private func changeFlag(from old: String, to new: String, name: String) throws {
        try openEditorInfo()
        let info = try editorFlag(old, checkpoint: "editor-before-\(name)")
        let buttons = try XCTUnwrap(info.flagButtons())
        tap(buttons[try XCTUnwrap(["None", "Pick", "Reject"].firstIndex(of: new))])
        _ = try editorFlag(new, checkpoint: "editor-after-\(name)")
        try returnToGrid()
        let caption = new == "None" ? "No flag" : new
        try flagGrid(caption, checkpoint: name)
        try filter("Flag", value: caption, stars: 0, flag: caption, both: new == "None", name: name)
    }

    private func labelGrid(_ label: String, checkpoint: String) throws -> String {
        let screen = try waitFor("grid label \(label)") { screen in
            screen.labelMark(self.coast, neighbor: self.hills, stars: 4, label: label) != nil &&
                screen.labelMark(self.hills, neighbor: self.coast, stars: 3, label: "No label") == "none"
        }
        let mark = try XCTUnwrap(screen.labelMark(coast, neighbor: hills, stars: 4, label: label))
        capture(checkpoint, screen, mark: mark)
        return mark
    }

    private func editorLabel(_ label: String, checkpoint: String) throws -> Screen {
        let screen = try waitFor("editor label \(label)") {
            $0.editorLabel() == label && $0.selectedRating() == 4 && $0.selectedFlag() == "None"
        }
        capture(checkpoint, screen)
        return screen
    }

    private func changeLabel(from old: String, to new: String, name: String) throws -> String {
        try openEditorInfo()
        let info = try editorLabel(old, checkpoint: "editor-before-\(name)")
        tap(try XCTUnwrap(info.named(old)))
        let menu = try waitFor("editor label menu") { $0.named("Red") != nil && $0.named("Purple") != nil && $0.named(new) != nil }
        tap(try XCTUnwrap(menu.named(new)))
        _ = try editorLabel(new, checkpoint: "editor-after-\(name)")
        try returnToGrid()
        let mark = try labelGrid(new, checkpoint: name)
        try filter("Label", value: new, stars: 4, both: new == "No label", name: name)
        return mark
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

    func testFlags() throws {
        openApp()
        try flagGrid("No flag", checkpoint: "initial-flag-grid")
        try changeFlag(from: "None", to: "Pick", name: "picked-grid")
        try changeFlag(from: "Pick", to: "Reject", name: "rejected-grid")
        app.terminate()
    }

    func testReopenFlags() throws {
        openApp()
        try flagGrid("Reject", checkpoint: "reopened-rejected-grid")
        try changeFlag(from: "Reject", to: "None", name: "cleared-flag-grid")
        app.terminate()
        openApp()
        try flagGrid("No flag", checkpoint: "reopened-cleared-flag-grid")
        try openEditorInfo()
        _ = try editorFlag("None", checkpoint: "reopened-cleared-flag-editor")
        app.terminate()
    }

    func testLabels() throws {
        openApp()
        try changeRating(from: 0, to: 4, name: "label-rating-grid")
        var old = "No label"
        var marks = Set<String>()
        for label in ["Red", "Yellow", "Green", "Blue", "Purple"] {
            let mark = try changeLabel(from: old, to: label, name: "grid-\(label.lowercased())")
            XCTAssertTrue(marks.insert(mark).inserted, "Label letterforms must be distinguishable")
            old = label
        }
        app.terminate()
    }

    func testReopenLabels() throws {
        openApp()
        _ = try labelGrid("Purple", checkpoint: "reopened-purple-grid")
        _ = try changeLabel(from: "Purple", to: "No label", name: "cleared-label-grid")
        app.terminate()
        openApp()
        _ = try labelGrid("No label", checkpoint: "reopened-cleared-label-grid")
        try openEditorInfo()
        _ = try editorLabel("No label", checkpoint: "reopened-cleared-label-editor")
        app.terminate()
    }
}
