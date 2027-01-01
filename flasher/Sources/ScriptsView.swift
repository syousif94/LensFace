import SwiftUI

/// The Scripts section: the scripts on the watch, an editor, and what the running one is doing.
struct ScriptsView: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var model: ScriptsModel
    @State private var selection: String?
    @State private var confirmingDelete = false

    var body: some View {
        if manager.connection == nil {
            NeedsWatch(manager: manager, what: "scripts")
        } else {
            VStack(spacing: 0) {
                HSplitView {
                    List(model.list.scripts, selection: $selection) { script in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(script.name)
                                if model.list.running == script.name {
                                    Image(systemName: "play.fill")
                                        .font(.caption2)
                                        .foregroundStyle(.green)
                                        .help("Running")
                                        .accessibilityLabel("Running")
                                }
                            }
                            Text(script.description).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        }
                        .padding(.vertical, 3)
                    }
                    .frame(minWidth: 180, idealWidth: 220, maxWidth: 260)

                    VStack(spacing: 0) {
                        if model.draft != nil {
                            editor
                        } else {
                            ContentUnavailableView("Choose a script", systemImage: "curlybraces",
                                                   description: Text("Scripts are small Rhai programs that run on the watch and can use its screen, buttons and sensors. You can also ask the watch to write one."))
                                .frame(maxHeight: .infinity)
                        }
                        activity
                    }
                    .frame(minWidth: 380, maxWidth: .infinity, maxHeight: .infinity)
                }
                StatusLine(text: model.status)
            }
            .toolbar {
                ToolbarItemGroup {
                    Button("New Script", systemImage: "plus") {
                        selection = nil
                        model.startNew()
                    }
                    .help("New script")
                }
                ToolbarItemGroup {
                    Button("Save", systemImage: "square.and.arrow.down") { Task { await model.save() } }
                        .keyboardShortcut("s")
                        .disabled(!model.canSave)
                        .help("Save the script on the watch")
                        .labelStyle(.titleAndIcon)
                    Button("Run", systemImage: "play.fill") { Task { await model.run() } }
                        .keyboardShortcut("r")
                        .disabled(!model.canSave)
                        .help("Save the script, then run it on the watch")
                        .labelStyle(.titleAndIcon)
                    Button("Stop", systemImage: "stop.fill") { Task { await model.stop() } }
                        .keyboardShortcut(".")
                        .disabled(model.list.running == nil)
                        .help("Stop the running script")
                        .labelStyle(.titleAndIcon)
                    Button("Delete", systemImage: "trash") {
                        if model.editing == nil { model.draft = nil } else { confirmingDelete = true }
                    }
                    .disabled(model.draft == nil)
                    .help("Delete the script")
                    .labelStyle(.titleAndIcon)
                }
            }
            // Read every two seconds while the section shows, to follow the running script.
            .task {
                while !Task.isCancelled {
                    await model.refresh()
                    try? await Task.sleep(nanoseconds: 2_000_000_000)
                }
            }
            .onChange(of: selection) { _, name in Task { await model.open(name) } }
            .onChange(of: model.editing) { _, name in if name != nil { selection = name } }
            .confirmationDialog("Delete the script “\(model.editing ?? "")”?", isPresented: $confirmingDelete) {
                Button("Delete", role: .destructive) {
                    selection = nil
                    Task { await model.delete() }
                }
                Button("Cancel", role: .cancel) {}
            }
        }
    }

    private var editor: some View {
        let draft = Binding(get: { model.draft ?? Script(name: "", description: "", code: "") }, set: { model.draft = $0 })
        return VStack(spacing: 0) {
            EditorFields(name: draft.name, description: draft.description, namePrompt: "Name", descriptionPrompt: "What the script does") {}
            CodeEditor(text: draft.code, failed: model.compileError != nil)
            if let error = model.compileError {
                Label {
                    Text(error).font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                } icon: {
                    Image(systemName: "xmark.octagon.fill")
                }
                .foregroundStyle(.red)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .background(.red.opacity(0.08))
            }
        }
    }

    /// The running script, the last error, and the lines the script printed.
    private var activity: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                if let running = model.list.running {
                    Image(systemName: "play.fill").foregroundStyle(.green)
                    Text("Running “\(running)”")
                } else {
                    Image(systemName: "stop.fill").foregroundStyle(.tertiary)
                    Text("Nothing is running").foregroundStyle(.secondary)
                }
                Spacer()
            }
            .font(.callout)
            if let error = model.list.error, !error.isEmpty {
                Text(error).font(.system(.callout, design: .monospaced)).foregroundStyle(.red).textSelection(.enabled)
            }
            if !model.list.log.isEmpty {
                ScrollView {
                    Text(model.list.log.joined(separator: "\n"))
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 110)
                .defaultScrollAnchor(.bottom)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }
}
