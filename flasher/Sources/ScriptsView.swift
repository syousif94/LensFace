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
                        VStack(alignment: .leading, spacing: 2) {
                            HStack {
                                Text(script.name)
                                if model.list.running == script.name {
                                    Image(systemName: "play.fill").font(.caption2).foregroundStyle(.green)
                                }
                            }
                            Text(script.description).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        }
                        .padding(.vertical, 2)
                    }
                    .frame(minWidth: 180, idealWidth: 220, maxWidth: 320)

                    VStack(spacing: 0) {
                        if model.draft != nil {
                            editor
                        } else {
                            ContentUnavailableView("Choose a script", systemImage: "curlybraces",
                                                   description: Text("Scripts are small Rhai programs that run on the watch and can use its screen, buttons and sensors. You can also ask the watch to write one."))
                                .frame(maxHeight: .infinity)
                        }
                        Divider()
                        activity
                    }
                    .frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
                }
                StatusLine(text: model.status)
            }
            .toolbar {
                ToolbarItemGroup {
                    Button("New", systemImage: "plus") {
                        selection = nil
                        model.startNew()
                    }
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
        return VStack(alignment: .leading, spacing: 10) {
            TextField("Name", text: draft.name, prompt: Text("Name"))
            TextField("Description", text: draft.description, prompt: Text("What the script does"))
            TextEditor(text: draft.code)
                .font(.system(.body, design: .monospaced))
                .autocorrectionDisabled()
                .scrollContentBackground(.hidden)
                .padding(6)
                .background(.background, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(model.compileError == nil ? AnyShapeStyle(.separator) : AnyShapeStyle(.red)))
            if let error = model.compileError {
                Text(error)
                    .font(.callout.monospaced())
                    .foregroundStyle(.red)
                    .textSelection(.enabled)
            }
            HStack {
                Button("Delete", role: .destructive) {
                    if model.editing == nil { model.draft = nil } else { confirmingDelete = true }
                }
                Spacer()
                Button("Save") { Task { await model.save() } }
                    .keyboardShortcut("s")
                    .disabled(!model.canSave)
                Button("Save and Run") { Task { await model.run() } }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut("r")
                    .disabled(!model.canSave)
            }
        }
        .textFieldStyle(.roundedBorder)
        .padding(14)
    }

    /// The running script, the last error, and the lines the script printed.
    private var activity: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                if let running = model.list.running {
                    Label("Running “\(running)”", systemImage: "play.fill").foregroundStyle(.green)
                    Spacer()
                    Button("Stop") { Task { await model.stop() } }
                } else {
                    Label("Nothing is running", systemImage: "stop.fill").foregroundStyle(.secondary)
                    Spacer()
                }
            }
            if let error = model.list.error, !error.isEmpty {
                Text(error).font(.callout.monospaced()).foregroundStyle(.red).textSelection(.enabled)
            }
            if !model.list.log.isEmpty {
                ScrollView {
                    Text(model.list.log.joined(separator: "\n"))
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 110)
                .defaultScrollAnchor(.bottom)
            }
        }
        .padding(12)
    }
}
