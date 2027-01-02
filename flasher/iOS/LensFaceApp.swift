import SwiftUI

@main
struct LensFaceApp: App {
    @StateObject private var model = PhoneModel.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView(model: model)
                .onAppear { model.start() }
                .onChange(of: phase) { _, now in
                    if now == .active { model.wake() }
                }
        }
    }
}

/// The way to a pairing while there is none; the watch once there is.
struct RootView: View {
    @ObservedObject var model: PhoneModel

    var body: some View {
        if model.face == nil {
            SetupView(model: model)
        } else {
            TabView {
                FaceView(model: model, screen: model.screen, chats: model.chats)
                    .tabItem { Label("Face", systemImage: "stopwatch") }
                ChatsView(model: model, chats: model.chats)
                    .tabItem { Label("Chats", systemImage: "bubble.left.and.bubble.right") }
                ScriptsView(model: model, scripts: model.scripts)
                    .tabItem { Label("Scripts", systemImage: "curlybraces") }
                SkillsView(model: model, skills: model.skills)
                    .tabItem { Label("Skills", systemImage: "lightbulb") }
            }
        }
    }
}

/// Green while the watch answers, orange while it sleeps, grey otherwise.
struct StatusDot: View {
    var status: PhoneModel.Status

    var body: some View {
        Circle()
            .fill(color)
            .frame(width: 9, height: 9)
            .accessibilityHidden(true)
    }

    private var color: Color {
        switch status {
        case .connected: .green
        case .asleep: .orange
        case .offline, .refused: Color(.tertiaryLabel)
        }
    }
}

/// A line of red or grey text at the foot of a list.
struct StatusFooter: View {
    var text: String?
    var isError = true

    var body: some View {
        if let text {
            Label(text, systemImage: isError ? "exclamationmark.triangle.fill" : "info.circle")
                .font(.footnote)
                .foregroundStyle(isError ? .red : .secondary)
        }
    }
}
