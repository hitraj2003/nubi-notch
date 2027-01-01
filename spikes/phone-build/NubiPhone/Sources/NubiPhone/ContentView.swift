import Foundation
import IrohLib
import Observation
import SwiftUI

private let protocolName = Data("nubi/try/0".utf8)

// Trial app: connects to the PC with its code, sends a line and shows the answer and the time it took.
@MainActor
@Observable
final class Trial {
    var code = ""
    var result = "Not connected"
    var busy = false

    func connect() async {
        busy = true
        defer { busy = false }
        result = "Connecting"
        do {
            result = try await Self.echo(code.trimmingCharacters(in: .whitespacesAndNewlines))
        } catch {
            result = "Failed: \(error)"
        }
    }

    private nonisolated static func echo(_ code: String) async throws -> String {
        let address = try EndpointTicket.fromString(str: code).endpointAddr()
        let endpoint = try await Endpoint.bind(options: EndpointOptions(preset: presetN0()))
        do {
            let start = ContinuousClock.now
            let connection = try await endpoint.connect(addr: address, alpn: protocolName)
            let stream = try await connection.openBi()
            try await stream.send().writeAll(buf: Data("hello from the phone".utf8))
            try await stream.send().finish()
            let answer = try await stream.recv().readToEnd(sizeLimit: 1024)
            let time = ContinuousClock.now - start
            try connection.close(errorCode: 0, reason: Data())
            try await endpoint.close()
            return "PC answered: \(String(decoding: answer, as: UTF8.self)) (\(time))"
        } catch {
            try? await endpoint.close()
            throw error
        }
    }
}

struct ContentView: View {
    @State private var trial = Trial()

    var body: some View {
        VStack(spacing: 16) {
            Text("Nubi connection test").font(.headline)
            TextField("Code from the PC", text: $trial.code, axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            Button("Connect") { Task { await trial.connect() } }
                .buttonStyle(.borderedProminent)
                .disabled(trial.busy || trial.code.isEmpty)
            Text(trial.result).textSelection(.enabled)
        }
        .padding()
    }
}
