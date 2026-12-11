import XCTest

/// Goes round the app against live YouTube Music, as a finger would, and takes a screenshot of
/// each stop: Home, Explore, a search, a track playing, Now Playing, its lyrics and the queue.
/// The screenshots are attached to the result and, with PRUNE_SCREENSHOTS set (the runner's
/// TEST_RUNNER_PRUNE_SCREENSHOTS), written there as PNGs.
final class TourTests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
        app.launch()
    }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        guard let dir = ProcessInfo.processInfo.environment["PRUNE_SCREENSHOTS"], !dir.isEmpty else { return }
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        try? screenshot.pngRepresentation.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    /// Waits for `seconds` without failing, for things that may or may not happen (a stream
    /// starting on a CI machine).
    private func settle(_ seconds: TimeInterval, until element: XCUIElement? = nil) {
        if let element {
            _ = element.waitForExistence(timeout: seconds)
        } else {
            _ = app.wait(for: .runningForeground, timeout: seconds)
            Thread.sleep(forTimeInterval: seconds)
        }
    }

    func testATourOfTheApp() {
        // Home, with the live feed.
        XCTAssertTrue(element("home-feed").waitForExistence(timeout: 60), "Home didn't load")
        settle(10, until: element("track-card"))
        settle(2)
        shot("01-home")

        app.tabBars.buttons["Explore"].tap()
        settle(30, until: app.staticTexts["New albums and singles"])
        settle(2)
        shot("02-explore")

        // A search, and a song from it.
        app.tabBars.buttons["Search"].tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText("Daft Punk Get Lucky")
        settle(3)
        shot("03-suggestions")
        field.typeText("\n")
        let row = app.buttons.matching(identifier: "track-row").firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 60), "No songs found")
        settle(2)
        shot("04-search")
        row.tap()

        let mini = element("mini-player")
        XCTAssertTrue(mini.waitForExistence(timeout: 30), "Nothing started playing")
        settle(20, until: app.buttons["Pause"])
        settle(3)
        shot("05-playing")

        // Now Playing, its lyrics and the queue.
        mini.coordinate(withNormalizedOffset: CGVector(dx: 0.35, dy: 0.5)).tap()
        XCTAssertTrue(element("now-playing").waitForExistence(timeout: 10), "Now Playing didn't open")
        settle(4)
        shot("06-now-playing")

        app.buttons["Lyrics"].tap()
        settle(15, until: element("lyrics"))
        settle(5)
        shot("07-lyrics")

        app.buttons["Queue"].tap()
        settle(3)
        shot("08-queue")
    }
}
