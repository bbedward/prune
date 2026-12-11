import CPruneCore
import Foundation

/// What the core sends that isn't an answer.
enum CoreEvent {
    case state(PlayerState)
    /// A real jump in position: a seek, a new track, or drift. Never play or pause.
    case seeked(Double)
    case lyrics(videoId: String, LyricsResult)
    case toast(String)
    case trackEnded(videoId: String)
}

extension CoreEvent: Decodable {
    private enum CodingKeys: String, CodingKey {
        case type, position, message, result
        case videoId = "video_id"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "state": self = .state(try PlayerState(from: decoder))
        case "seeked": self = .seeked(try c.decode(Double.self, forKey: .position))
        case "lyrics":
            self = .lyrics(videoId: try c.decode(String.self, forKey: .videoId), try c.decode(LyricsResult.self, forKey: .result))
        case "toast": self = .toast(try c.decode(String.self, forKey: .message))
        case "track_ended": self = .trackEnded(videoId: try c.decode(String.self, forKey: .videoId))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "An unknown event, \(other)")
        }
    }
}

/// The app's end of the Rust core: commands go in as JSON envelopes, events come out as JSON.
/// Events and answers are decoded on a background queue in the order they came; events are handed
/// to the main thread.
final class CoreBridge: @unchecked Sendable {
    struct CoreError: Error, LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    /// Called on the main thread with each event that isn't an answer.
    var onEvent: ((CoreEvent) -> Void)?

    private let decoding = DispatchQueue(label: "eat.prune.ios.events", qos: .userInitiated)
    private let lock = NSLock()
    private var nextID: UInt64 = 0
    /// What to do with each answer, on the decoding queue: whether it went well, and its value.
    private var answers: [UInt64: (Bool, Data, String?) -> Void] = [:]

    static let decoder = JSONDecoder()
    static let encoder = JSONEncoder()

    func start(config: [String: Any]) -> Bool {
        guard let json = Self.json(config) else { return false }
        let context = Unmanaged.passUnretained(self).toOpaque()
        return json.withCString { prune_core_start($0, coreEvent, context) }
    }

    func flush() {
        prune_core_flush()
    }

    /// Sends a command and waits for its answer, decoded off the main thread.
    func call<Answer: Decodable>(_ type: String, _ fields: [String: Any] = [:], as: Answer.Type = Answer.self) async throws -> Answer {
        try await withCheckedThrowingContinuation { continuation in
            let id = register { ok, data, error in
                guard ok else {
                    continuation.resume(throwing: CoreError(message: error ?? "Something went wrong."))
                    return
                }
                do {
                    continuation.resume(returning: try Self.decoder.decode(Answer.self, from: data))
                } catch {
                    continuation.resume(throwing: CoreError(message: "The core's answer can't be read: \(error)"))
                }
            }
            post(Self.envelope(id: id, type: type, fields: fields))
        }
    }

    /// Sends a command whose answer doesn't matter.
    func send(_ type: String, _ fields: [String: Any] = [:]) {
        post(Self.envelope(id: 0, type: type, fields: fields))
    }

    /// Asks the player to do something.
    func send(_ command: PlayerCommand) {
        send("player", ["command": Self.object(command)])
    }

    /// The envelope of one command, as `api::Envelope` reads it.
    static func envelope(id: UInt64, type: String, fields: [String: Any]) -> [String: Any] {
        var command = fields
        command["type"] = type
        return ["id": id, "command": command]
    }

    /// A value as the JSON object a command carries.
    static func object<Value: Encodable>(_ value: Value) -> Any {
        guard let data = try? encoder.encode(value) else { return [:] }
        return (try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])) ?? [:]
    }

    private func register(_ answer: @escaping (Bool, Data, String?) -> Void) -> UInt64 {
        lock.withLock {
            nextID += 1
            answers[nextID] = answer
            return nextID
        }
    }

    private func post(_ envelope: [String: Any]) {
        guard let json = Self.json(envelope) else { return }
        json.withCString { prune_core_command($0) }
    }

    fileprivate func received(_ data: Data) {
        decoding.async { [weak self] in
            guard let self, let event = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
            if event["type"] as? String == "reply" {
                let id = (event["id"] as? NSNumber)?.uint64Value ?? 0
                guard id != 0, let answer = self.lock.withLock({ self.answers.removeValue(forKey: id) }) else { return }
                let value = (try? JSONSerialization.data(withJSONObject: event["value"] ?? NSNull(), options: [.fragmentsAllowed])) ?? Data()
                answer(event["ok"] as? Bool == true, value, event["error"] as? String)
                return
            }
            do {
                let decoded = try Self.decoder.decode(CoreEvent.self, from: data)
                DispatchQueue.main.async { self.onEvent?(decoded) }
            } catch {
                print("prune: an event can't be read: \(error)")
            }
        }
    }

    private static func json(_ object: [String: Any]) -> String? {
        guard let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}

private func coreEvent(_ json: UnsafePointer<CChar>?, _ context: UnsafeMutableRawPointer?) {
    guard let json, let context else { return }
    let data = Data(bytes: json, count: strlen(json))
    Unmanaged<CoreBridge>.fromOpaque(context).takeUnretainedValue().received(data)
}
